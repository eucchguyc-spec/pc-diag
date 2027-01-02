//! One DX12 context per worker, never transferred between threads.
use super::{
    fp16_round,
    run::{Run, log},
};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use diag_model::{AiGpuMode as Mode, AiGpuReport, Severity, TestCompletionVerdict as Verdict};
use diag_platform::ai_gpu::{Compute, expected_golden};
use std::{
    sync::{Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

/// A regular Barrier cannot release peers if queue creation fails, one GPU
/// disappears or the user stops while the others are waiting.
#[derive(Default)]
struct Gate {
    inner: Mutex<(u64, usize)>,
    changed: Condvar,
}
impl Gate {
    fn interrupted(&self, n: usize, stop: impl Fn() -> bool) -> bool {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let epoch = state.0;
        state.1 += 1;
        if state.1 == n {
            *state = (epoch.wrapping_add(1), 0);
            self.changed.notify_all();
        }
        while epoch == state.0 && !stop() {
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(10))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        stop()
    }
}

#[derive(Default)]
struct Launch {
    first: Option<Instant>,
    last: Option<Instant>,
    count: usize,
}
impl Launch {
    fn add(&mut self, now: Instant, n: usize) -> Option<f64> {
        self.first = Some(self.first.map_or(now, |v| v.min(now)));
        self.last = self.last.max(Some(now));
        self.count += 1;
        if self.count < n {
            return None;
        }
        let delta = self.last?.duration_since(self.first?).as_secs_f64() * 1e3;
        *self = Self::default();
        Some(delta)
    }
}

#[derive(Default)]
struct Rates {
    relays: u64,
    seconds: f64,
    bytes: u64,
}
impl Rates {
    fn record(&mut self, report: &mut AiGpuReport, delay: f64, bytes: usize) {
        self.relays += 1;
        self.seconds += delay;
        self.bytes += bytes as u64;
        report.relay_ms = Some(1e3 * self.seconds / self.relays as f64);
        if self.seconds > 0. {
            report.relay_gbps = Some(self.bytes as f64 / 1e9 / self.seconds);
        }
    }
}

struct Packet {
    data: Vec<f32>,
    sent: Instant,
    readback: f64,
}
struct Team {
    gate: Gate,
    launch: Mutex<Launch>,
    relays: Mutex<Rates>,
    pipes: Vec<(Sender<Packet>, Receiver<Packet>)>,
}
impl Team {
    fn new(n: usize) -> Self {
        Self {
            gate: Gate::default(),
            launch: Mutex::default(),
            relays: Mutex::default(),
            pipes: (0..n).map(|_| bounded(2)).collect(),
        }
    }
    fn wait(&self, run: &Run<'_>) -> bool {
        self.gate.interrupted(self.pipes.len(), || run.stopped())
    }
    fn input(&self, i: usize, count: usize, run: &Run<'_>) -> Result<(Vec<f32>, f64), String> {
        let mut data = Vec::new();
        let mut elapsed: f64 = 0.;
        for _ in 0..count {
            let packet = loop {
                if run.stopped() {
                    return Err("cancelled".into());
                }
                match self.pipes[i].1.recv_timeout(Duration::from_millis(10)) {
                    Ok(x) => break x,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(_) => return Err("activation channel".into()),
                }
            };
            elapsed = elapsed.max(packet.sent.elapsed().as_secs_f64() + packet.readback);
            if data.is_empty() {
                data = packet.data;
            } else {
                for (dst, src) in data.iter_mut().zip(packet.data) {
                    *dst = (*dst + src) * 0.5;
                }
            }
        }
        Ok((data, elapsed))
    }
    fn relay(&self, i: usize, both: bool, out: Vec<f32>, readback: f64) -> Result<(), String> {
        let sent = Instant::now();
        let n = self.pipes.len();
        let send = |dest: usize, data| {
            self.pipes[dest]
                .0
                .try_send(Packet {
                    data,
                    sent,
                    readback,
                })
                .map_err(|_| "activation queue out of phase".to_string())
        };
        if both && n > 2 {
            send((i + n - 1) % n, out.clone())?;
        }
        send((i + 1) % n, out)
    }
}

// Golden GEMM uses exactly representable positive integer values. Compare
// both the checksum and every element, including individual mantissa bits.
fn checksum(values: &[f32]) -> u64 {
    values.iter().fold(0xcbf29ce484222325u64, |hash, x| {
        (hash ^ u64::from(x.to_bits())).wrapping_mul(0x100000001b3)
    })
}

fn mismatch(r: &mut AiGpuReport, i: usize, reason: String) -> bool {
    r.gpus[i].sdc_error_count += 1;
    log(r, Some(i), Severity::Fail, format!("SDC · {reason}"));
    if r.config.abort_on_sdc && r.verdict.is_none() {
        r.status = format!("GPU #{} · SDC", r.gpus[i].device.gpu_index);
        r.verdict = Some(Verdict::Failed);
    }
    r.config.abort_on_sdc
}
fn verify(r: &mut AiGpuReport, i: usize, expected: &[f32], actual: &[f32]) -> bool {
    r.gpus[i].checks += 1;
    let target = checksum(expected);
    let got = checksum(actual);
    if got == target && actual == expected && actual.iter().all(|x| x.is_finite()) {
        return false;
    }
    mismatch(r, i, format!("GEMM · {got:016X} ≠ {target:016X}"))
}

fn worker(run: &Run<'_>, team: &Team, i: usize) -> Result<(), String> {
    let device = &run.devices[i];
    let stop = || run.interrupt(i);
    let used = run.report().gpus[i].reading.telemetry.vram_used_bytes;
    let mut engine = Compute::new_with_usage(&device.luid, run.cfg.vram_pct, used, &stop)?;
    let reference = expected_golden();
    {
        let mut r = run.report();
        let actual = engine.allocated_mib();
        r.gpus[i].allocated_mib = actual;
        r.gpus[i].device.fp16 = engine.fp16();
        r.gpus[i].device.precision = engine.precision_label().into();
        if actual < device.vram_mib * u64::from(run.cfg.vram_pct) / 100 {
            log(
                &mut r,
                Some(i),
                Severity::Info,
                format!("顯示預留 / 預算限制 · 實配 {actual} MiB"),
            );
        }
        r.gpus[i].status = "已就緒".into();
    }
    if team.wait(run) || stop() {
        return Ok(());
    }
    run.compute_start.get_or_init(Instant::now);
    {
        let mut report = run.report();
        if report.verdict.is_none() {
            report.status = "運算中".into();
        }
    }
    let sync = run.cfg.mode == Mode::MultiGpuSyncBurst;
    let pipeline = run.cfg.mode == Mode::MultiGpuPipeline;
    let mut local = Vec::new();
    let mut phase = 0u64;
    let mut flops = 0u64;
    let mut tokens = 0u64;
    let mut measured = Instant::now();
    while !stop() {
        let prefill = phase.is_multiple_of(2);
        let pair = phase / 2;
        let fp16 = fp16_round(pair, run.cfg.fp16_ratio_pct);
        let sources = if pipeline && (i > 0 || phase > 0) {
            1
        } else if sync && phase > 0 {
            (team.pipes.len() - 1).min(2)
        } else {
            0
        };
        let (input, delay) = if sources > 0 {
            team.input(i, sources, run)?
        } else {
            (std::mem::take(&mut local), 0.)
        };
        {
            let mut r = run.report();
            let g = &mut r.gpus[i];
            g.active_round = Some(pair + 1);
            g.status = format!(
                "{} · {}",
                if prefill { "Prefill" } else { "Decode" },
                if fp16 {
                    if engine.fp16() {
                        "FP16"
                    } else {
                        "FP16(模擬)"
                    }
                } else {
                    "Int4"
                }
            );
        }
        let mut launch = None;
        let mut gate = || {
            if sync {
                // Rendezvous for Decode too. Otherwise fast GPUs could queue the next
                // phase before all peers have consumed the current phase's tensors.
                if team.wait(run) || stop() {
                    return true;
                }
                if prefill {
                    launch = Some(Instant::now());
                }
            }
            false
        };
        let step = engine.step(prefill, fp16, &input, &stop, &mut gate)?;
        if let Some(t) = launch {
            let skew = team
                .launch
                .lock()
                .map_err(|_| "sync launch")?
                .add(t, team.pipes.len());
            if let Some(ms) = skew {
                let mut r = run.report();
                r.max_sync_skew_ms = Some(r.max_sync_skew_ms.unwrap_or(0.).max(ms));
            }
        }
        if sources > 0 {
            team.relays.lock().map_err(|_| "relay timing")?.record(
                &mut run.report(),
                delay + step.upload_secs,
                std::mem::size_of_val(input.as_slice()),
            );
        }
        flops += step.flops;
        tokens += step.tokens;
        let elapsed = measured.elapsed().as_secs_f64();
        {
            let mut r = run.report();
            let g = &mut r.gpus[i];
            if !prefill {
                g.rounds += 1;
                g.fp16_rounds += u64::from(fp16);
            }
            if elapsed >= 0.25 || phase == 1 {
                g.tflops = flops as f64 / elapsed / 1e12;
                g.tokens_per_sec = tokens as f64 / elapsed;
                flops = 0;
                tokens = 0;
                measured = Instant::now();
            }
            if step.invalid && mismatch(&mut r, i, format!("NaN / Inf · #{}", pair + 1)) {
                run.stop();
                return Ok(());
            }
        }
        if !prefill && pair.is_multiple_of(8) && !stop() {
            let out = engine.golden()?;
            if verify(&mut run.report(), i, &reference, &out) {
                run.stop();
                return Ok(());
            }
        }
        if pipeline || sync {
            team.relay(i, sync, step.output, step.readback_secs)?;
        } else {
            local = step.output;
        }
        phase += 1;
    }
    Ok(())
}

pub(super) fn run_all(run: &Run<'_>) {
    let team = Team::new(run.devices.len());
    thread::scope(|scope| {
        for i in 0..run.devices.len() {
            let team = &team;
            let task = thread::Builder::new()
                .name(format!("diag-dx12-{i}"))
                .spawn_scoped(scope, move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        worker(run, team, i)
                    }));
                    match result {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => run.failure(i, e),
                        Err(_) => run.failure(i, "DX12 worker panic".into()),
                    }
                });
            if let Err(e) = task {
                run.failure(i, e.to_string());
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::{AiGpuDevice, AiGpuRow};
    #[test]
    fn exact_bits_and_nonfinite_are_attributed_to_selected_hardware() {
        let mut r = AiGpuReport {
            gpus: vec![AiGpuRow {
                device: AiGpuDevice {
                    gpu_index: 6,
                    ..Default::default()
                },
                rounds: 9,
                ..Default::default()
            }],
            ..Default::default()
        };
        let expected = expected_golden();
        assert!(!verify(&mut r, 0, &expected, &expected));
        for bad in [
            f32::from_bits(expected[4].to_bits() ^ 1),
            f32::NAN,
            f32::INFINITY,
        ] {
            let mut actual = expected.clone();
            actual[4] = bad;
            assert!(verify(&mut r, 0, &expected, &actual));
            assert_eq!(r.events.last().unwrap().gpu_index, Some(6));
            assert_eq!(r.events.last().unwrap().round, Some(9));
        }
        assert_eq!(r.gpus[0].sdc_error_count, 3);
    }
    #[test]
    fn prefill_error_is_numbered_before_decode_finishes() {
        let mut report = AiGpuReport {
            gpus: vec![AiGpuRow {
                active_round: Some(1),
                ..Default::default()
            }],
            ..Default::default()
        };
        report.config.abort_on_sdc = false;
        assert!(!mismatch(&mut report, 0, "NaN".into()));
        assert_eq!(report.events[0].round, Some(1));
        assert_eq!(report.gpus[0].rounds, 0);
        assert_eq!(report.error_count, 1);
    }
    #[test]
    fn concurrent_exchange_keeps_phases_separate() {
        for n in [2, 4] {
            let team = Team::new(n);
            // First send mimics prefill. Workers consume and meet before
            // sending Decode, so no fast peer can overtake a slow one.
            let timeout = Duration::from_secs(5);
            let start = Instant::now();
            thread::scope(|scope| {
                for (slot, (_, rx)) in team.pipes.iter().enumerate() {
                    let team = &team;
                    scope.spawn(move || {
                        for phase in 0..64 {
                            assert!(!team.gate.interrupted(n, || start.elapsed() >= timeout));
                            team.relay(slot, true, vec![phase as f32], 0.).unwrap();
                            for _ in 0..(n - 1).min(2) {
                                assert_eq!(rx.recv_timeout(timeout).unwrap().data, [phase as f32]);
                            }
                        }
                    });
                }
            });
            let first = vec![9.];
            for slot in 0..n {
                team.relay(slot, false, first.clone(), 0.).unwrap();
                assert_eq!(team.pipes[(slot + 1) % n].1.try_recv().unwrap().data, first);
            }
        }
    }
    #[test]
    fn interrupted_gate_and_bidirectional_exchange() {
        let gate = Gate::default();
        assert!(gate.interrupted(3, || true));
        let mut launch = Launch::default();
        let t = Instant::now();
        assert_eq!(launch.add(t, 2), None);
        assert_eq!(launch.add(t + Duration::from_micros(250), 2), Some(0.25));
        for n in [2, 3, 4] {
            let team = Team::new(n);
            for i in 0..n {
                team.relay(i, true, vec![i as f32], 0.).unwrap();
            }
            for (i, pipe) in team.pipes.iter().enumerate() {
                let values: Vec<_> = pipe.1.try_iter().map(|p| p.data[0] as usize).collect();
                assert_eq!(values.len(), (n - 1).min(2));
                assert!(values.contains(&((i + 1) % n)) && values.contains(&((i + n - 1) % n)));
            }
        }
    }
}
