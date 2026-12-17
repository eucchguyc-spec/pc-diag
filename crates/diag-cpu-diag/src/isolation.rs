//! One disposable process per logical worker. Native exceptions never unwind
//! through Rust frames or resume a damaged instruction in the controller.
//! A worker may run only its fixed kernel and only after the job is armed.
mod mapping;
use crate::kernels::Kernels;
use diag_model::{CpuAffinity, WorkloadKind, WorkloadStageConfig};
use mapping::{Job, Mapping, Shared, Slot};
use std::{
    io,
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::atomic::Ordering::{Acquire, Relaxed, Release},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::System::{
    Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode},
    Threading::CREATE_NO_WINDOW,
};

const FLAG: &str = "--cpu-diag-worker-v1";
const READY: u64 = 1;
const COMPLETE: u64 = 2;
const MISMATCH: u64 = 3;
const BIND_FAILED: u64 = 4;
const CANCELLED: u64 = 5;
const LIMIT: Duration = Duration::from_secs(30);
const RUNNING: u64 = 6;
const TIMED_OUT: u64 = 7;
const PROVIDER_FAILED: u64 = 8;
const SETUP_MEMORY_FAILED: u64 = 9;
const SETUP_WRITE_DETECTED: u64 = 10;

#[derive(serde::Serialize, serde::Deserialize)]
struct Assignment {
    slot: usize,
    affinity: CpuAffinity,
    stage: WorkloadStageConfig,
    stop_first: bool,
    check_only: bool,
}

/// Routed before any configuration, event collection, UAC helper or UI code.
pub fn worker_entry() {
    if std::env::args_os().nth(1).is_some_and(|arg| arg == FLAG) {
        let status = child().map_or(120, |()| 0);
        std::process::exit(status);
    }
}

fn write_counts() -> io::Result<(u64, u64)> {
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters, IO_COUNTERS};
    let mut io = IO_COUNTERS::default();
    // SAFETY: the pseudo-handle is local, and io is an initialized, writable SDK record.
    unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut io) }?;
    Ok((io.WriteOperationCount, io.WriteTransferCount))
}

fn child() -> io::Result<()> {
    use std::io::Read;
    // SAFETY: affects only the disposable child. Normal Windows exception
    // termination and its NTSTATUS are preserved, without a modal fault dialog.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    let mut bytes = Vec::new();
    std::io::stdin().take(4097).read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (name, task): (String, Assignment) = serde_json::from_slice(&bytes)?;
    let map = Mapping::open(&name)?;
    let shared = map.get();
    let slot = shared
        .slots
        .get(task.slot)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let cfg = diag_model::CpuDegradationConfig {
        stages: vec![task.stage.clone()],
        ..Default::default()
    };
    cfg.validate()?;
    if slot.pid.load(Acquire) != u64::from(std::process::id()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let Ok(_guard) = diag_platform::cpu_topology::pin(task.affinity.group, task.affinity.logical)
    else {
        slot.state.store(BIND_FAILED, Release);
        return Ok(());
    };
    let setup = task.stage.kind == WorkloadKind::WindowsSetupSimulation;
    // Only the isolated known-answer check inspects the process I/O counters.
    // Include initialization and teardown, exclude parent reporting and IPC.
    let baseline = (setup && task.check_only).then(write_counts).transpose()?;
    let mut work = Kernels::new(task.stage.kind);
    if !work.available() {
        slot.state.store(
            if setup {
                SETUP_MEMORY_FAILED
            } else {
                PROVIDER_FAILED
            },
            Release,
        );
        return Ok(());
    }
    slot.state.store(READY, Release);
    let waiting = Instant::now();
    while shared.start.load(Acquire) == 0 {
        if waiting.elapsed() > LIMIT {
            slot.state.store(TIMED_OUT, Release);
            return Ok(());
        }
        if shared.stop.load(Acquire) != 0 {
            slot.state.store(CANCELLED, Release);
            return Ok(());
        }
        thread::sleep(Duration::from_millis(1));
    }
    slot.state.store(RUNNING, Release);
    if task.check_only {
        match work.verify(0, &shared.symbols) {
            Ok(()) => {
                slot.blocks.store(1, Relaxed);
                slot.state.store(COMPLETE, Release);
            }
            Err((expected, actual)) => {
                if !work.available() {
                    slot.state.store(PROVIDER_FAILED, Release);
                    return Ok(());
                }
                slot.expected.store(expected, Relaxed);
                slot.actual.store(actual, Relaxed);
                slot.state.store(MISMATCH, Release);
            }
        }
    } else {
        execute(&task, shared, slot, &mut work);
    }
    drop(work);
    if let Some(before) = baseline
        && write_counts()? != before
    {
        slot.state.store(SETUP_WRITE_DETECTED, Release);
    }
    Ok(())
}

fn idle_time(stage: &WorkloadStageConfig, jitter: u64) -> Duration {
    match (stage.kind, stage.pulse_jitter) {
        (WorkloadKind::WindowsSetupSimulation, true) => Duration::from_micros(1000 + jitter % 4001),
        (WorkloadKind::WindowsSetupSimulation, false) => {
            Duration::from_millis(stage.pulse_idle_ms.unwrap_or(3))
        }
        (WorkloadKind::JitTlsBurst, true) => Duration::from_millis(5 + jitter % 31),
        (WorkloadKind::JitTlsBurst, false) => {
            Duration::from_millis(stage.pulse_idle_ms.unwrap_or(10))
        }
        _ => Duration::ZERO,
    }
}

fn execute(task: &Assignment, shared: &Shared, slot: &Slot, work: &mut Kernels) {
    let stage = &task.stage;
    let limit = Duration::from_secs(stage.duration_secs.into());
    let start = Instant::now();
    let pulse = matches!(
        stage.kind,
        WorkloadKind::JitTlsBurst | WorkloadKind::WindowsSetupSimulation
    );
    let mut iteration = 0u64;
    let mut heartbeat = shared.heartbeat.load(Acquire);
    let mut seen = Instant::now();
    let mut unit = 0u64;
    let mut jitter = (task.slot as u64 + 1).wrapping_mul(0x9e3779b97f4a7c15);
    while start.elapsed() < limit {
        let burst = Instant::now();
        // A build unit consists of short independently checked translation
        // chunks. All workers share the same atomic symbol slots.
        let quantum = if pulse {
            stage
                .pulse_active_ms
                .unwrap_or(if stage.kind == WorkloadKind::WindowsSetupSimulation {
                    35
                } else {
                    25
                })
        } else if stage.kind == WorkloadKind::ParallelBuild {
            10 + unit % 21
        } else {
            4
        };
        let active = Duration::from_millis(quantum).min(limit.saturating_sub(start.elapsed()));
        loop {
            if shared.stop.load(Acquire) != 0 {
                slot.state.store(CANCELLED, Release);
                return;
            }
            let pulse = shared.heartbeat.load(Acquire);
            if pulse != heartbeat {
                heartbeat = pulse;
                seen = Instant::now();
            } else if seen.elapsed() >= Duration::from_secs(3) {
                slot.state.store(TIMED_OUT, Release);
                shared.stop.store(1, Release);
                return;
            }
            if let Err((expected, actual)) = work.verify(iteration, &shared.symbols) {
                if !work.available() {
                    slot.state.store(PROVIDER_FAILED, Release);
                    return;
                }
                slot.expected.store(expected, Relaxed);
                slot.actual.store(actual, Relaxed);
                slot.state.store(MISMATCH, Release);
                if task.stop_first {
                    shared.stop.store(1, Release);
                }
                return;
            }
            iteration += 1;
            slot.blocks.store(iteration, Release);
            if burst.elapsed() >= active {
                break;
            }
        }
        unit += 1;
        if pulse {
            jitter ^= jitter << 13;
            jitter ^= jitter >> 7;
            jitter ^= jitter << 17;
            let nap = idle_time(stage, jitter).min(limit.saturating_sub(start.elapsed()));
            let idle = Instant::now();
            while idle.elapsed() < nap && shared.stop.load(Acquire) == 0 {
                thread::sleep(
                    nap.saturating_sub(idle.elapsed())
                        .min(Duration::from_millis(5)),
                );
            }
        }
    }
    slot.state.store(COMPLETE, Release);
}

#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Completed,
    Cancelled,
    Mismatch { expected: u64, actual: u64 },
    Exception(u32),
    Unavailable(String),
}
pub(crate) struct ResultRow {
    pub affinity: CpuAffinity,
    pub blocks: u64,
    pub outcome: Outcome,
}
struct Process {
    child: Child,
    affinity: CpuAffinity,
    done: bool,
}
impl Drop for Process {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
pub(crate) struct Group {
    mapping: Mapping,
    job: Job,
    processes: Vec<Process>,
}
impl Group {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            mapping: Mapping::new()?,
            job: Job::new()?,
            processes: Vec::new(),
        })
    }
    pub fn add(
        &mut self,
        affinity: CpuAffinity,
        stage: &WorkloadStageConfig,
        stop_first: bool,
    ) -> io::Result<()> {
        self.spawn(affinity, stage, stop_first, false)
    }
    fn spawn(
        &mut self,
        affinity: CpuAffinity,
        stage: &WorkloadStageConfig,
        stop_first: bool,
        check_only: bool,
    ) -> io::Result<()> {
        use std::io::Write;
        let slot = self.processes.len();
        let row = self
            .mapping
            .get()
            .slots
            .get(slot)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let assignment = Assignment {
            slot,
            affinity,
            stage: stage.clone(),
            stop_first,
            check_only,
        };
        let payload = serde_json::to_vec(&(&self.mapping.name, assignment))?;
        let child = Command::new(std::env::current_exe()?)
            .arg(FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()?;
        let mut process = Process {
            child,
            affinity,
            done: false,
        };
        // An unassigned child cannot begin work. Closing the pipe on parent
        // death exits the bootstrap even before AssignProcessToJobObject.
        self.job.add(&process.child)?;
        row.pid.store(process.child.id().into(), Release);
        process
            .child
            .stdin
            .take()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .write_all(&payload)?;
        self.processes.push(process);
        Ok(())
    }
    pub fn ready(&self) -> bool {
        self.processes
            .iter()
            .enumerate()
            .all(|(i, p)| p.done || self.mapping.get().slots[i].state.load(Acquire) == READY)
    }
    pub fn heartbeat(&self) {
        self.mapping.get().heartbeat.fetch_add(1, Release);
    }
    pub fn active(&self, cores: &mut Vec<usize>) {
        cores.clear();
        cores.extend(
            self.processes
                .iter()
                .filter(|p| !p.done)
                .map(|p| p.affinity.core_index),
        );
        cores.sort_unstable();
        cores.dedup();
    }
    pub fn done(&self) -> bool {
        self.processes.iter().all(|p| p.done)
    }
    pub fn start(&self) {
        self.mapping.get().start.store(1, Release);
    }
    pub fn stop(&self) {
        self.mapping.get().stop.store(1, Release);
    }
    pub fn reap(&mut self) -> io::Result<Vec<ResultRow>> {
        let mut rows = Vec::new();
        for (i, p) in self
            .processes
            .iter_mut()
            .enumerate()
            .filter(|(_, p)| !p.done)
        {
            if let Some(status) = p.child.try_wait()? {
                p.done = true;
                let slot = &self.mapping.get().slots[i];
                let outcome = classify(slot, status.code().unwrap_or(-1) as u32);
                rows.push(ResultRow {
                    affinity: p.affinity,
                    blocks: slot.blocks.load(Acquire),
                    outcome,
                });
            }
        }
        Ok(rows)
    }
}

/// One known-answer block per kernel, without a timed workload or a verdict.
pub fn check_workers(target: CpuAffinity) -> io::Result<()> {
    check_selected_workers(target, None).map(|_| ())
}

pub fn check_selected_workers(
    target: CpuAffinity,
    only: Option<WorkloadKind>,
) -> io::Result<usize> {
    let mut count = 0;
    for kind in WorkloadKind::ALL
        .into_iter()
        .filter(|k| only.is_none_or(|only| only == *k))
    {
        let mut group = Group::new()?;
        let stage = WorkloadStageConfig {
            kind,
            enabled: true,
            duration_secs: 1,
            ..Default::default()
        };
        group.spawn(target, &stage, true, true)?;
        group.start();
        let queued = Instant::now();
        loop {
            if let Some(row) = group.reap()?.pop() {
                if row.outcome != Outcome::Completed || row.blocks != 1 {
                    return Err(io::Error::other(format!("{kind:?} {:?}", row.outcome)));
                }
                count += 1;
                break;
            }
            if queued.elapsed() >= LIMIT {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(Duration::from_millis(3));
        }
    }
    Ok(count)
}

fn classify(slot: &Slot, code: u32) -> Outcome {
    match code {
        0xc0000005
        | 0xc000001d
        | 0xc0000094
        | 0xc0000095
        | 0xc000008d..=0xc0000093
        | 0xc0000096
        | 0xc00000fd
        | 0xc0000374
        | 0xc0000409
            if slot.state.load(Acquire) == RUNNING =>
        {
            return Outcome::Exception(code);
        }
        0 => {}
        other => return Outcome::Unavailable(format!("WorkerExit:0x{other:08X}")),
    }
    match slot.state.load(Acquire) {
        COMPLETE if slot.blocks.load(Acquire) > 0 => Outcome::Completed,
        CANCELLED => Outcome::Cancelled,
        MISMATCH => Outcome::Mismatch {
            expected: slot.expected.load(Acquire),
            actual: slot.actual.load(Acquire),
        },
        BIND_FAILED => Outcome::Unavailable("AffinityUnavailable".into()),
        TIMED_OUT => Outcome::Unavailable("WorkerTimeout".into()),
        PROVIDER_FAILED => Outcome::Unavailable("AesGcmUnavailable".into()),
        SETUP_MEMORY_FAILED => Outcome::Unavailable("SetupMemoryUnavailable".into()),
        SETUP_WRITE_DETECTED => Outcome::Unavailable("SetupUnexpectedWrite".into()),
        _ => Outcome::Unavailable("WorkerIncomplete".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deployment_uses_microsecond_jitter_and_preserves_jit_timing() {
        let mut s = WorkloadStageConfig {
            kind: WorkloadKind::WindowsSetupSimulation,
            pulse_jitter: true,
            ..Default::default()
        };
        for (r, us) in [(0, 1000), (10, 1010), (4000, 5000), (4001, 1000)] {
            assert_eq!(idle_time(&s, r), Duration::from_micros(us));
        }
        s.pulse_jitter = false;
        assert_eq!(idle_time(&s, 0), Duration::from_millis(3));
        s.pulse_idle_ms = Some(8);
        assert_eq!(idle_time(&s, 1), Duration::from_millis(8));
        s.kind = WorkloadKind::JitTlsBurst;
        s.pulse_jitter = true;
        assert_eq!(idle_time(&s, 0), Duration::from_millis(5));
        assert_eq!(idle_time(&s, 30), Duration::from_millis(35));
    }
    #[test]
    fn missing_exit_or_empty_work_never_becomes_a_pass() {
        let m = Mapping::new().unwrap();
        let slot = &m.get().slots[0];
        assert!(matches!(classify(slot, 0), Outcome::Unavailable(_)));
        assert!(matches!(
            classify(slot, 0xc0000005),
            Outcome::Unavailable(_)
        ));
        slot.state.store(TIMED_OUT, Release);
        assert!(matches!(classify(slot, 0), Outcome::Unavailable(_)));
        slot.state.store(RUNNING, Release);
        assert_eq!(classify(slot, 0xc0000005), Outcome::Exception(0xc0000005));
        assert_eq!(classify(slot, 0xc000001d), Outcome::Exception(0xc000001d));
        assert!(matches!(classify(slot, 120), Outcome::Unavailable(_)));
        let child = Mapping::open(&m.name).unwrap();
        child.get().slots[0].blocks.store(2, Release);
        child.get().slots[0].state.store(COMPLETE, Release);
        assert_eq!(classify(slot, 0), Outcome::Completed);
    }
}
