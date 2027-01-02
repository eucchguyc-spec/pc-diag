use super::{
    pipeline::Kernels,
    queue::{Queue, Staging},
    *,
};
use std::time::Instant;

// A slab contains 16,384 pages. Decode writes one f32 per page and Prefill
// one per four pages. The final dword is a sticky NaN/Inf flag (llm.hlsl).
const SLAB_MIB: u64 = 64;
const PAGES_PER_MIB: u32 = 256;
const OUTPUT_BYTES: usize = 65_536 + 4;
const ACTIVATIONS: usize = 4096;
const INPUT_BYTES: usize = ACTIVATIONS * 4;

struct Slab {
    weights: ID3D12Resource,
    pages: u32,
}

#[derive(Clone, Copy)]
enum Stage {
    Init,
    Prefill,
    Decode,
    Golden,
}

pub struct Step {
    pub flops: u64,
    pub tokens: u64,
    pub output: Vec<f32>,
    pub invalid: bool,
    pub upload_secs: f64,
    pub readback_secs: f64,
}

pub struct Compute {
    queue: Queue,
    kernels: Kernels,
    slabs: Vec<Slab>,
    upload: Staging,
    zeros: Staging,
    readback: Staging,
    incoming: ID3D12Resource,
    results: ID3D12Resource,
}

fn cancelled(stop: &dyn Fn() -> bool) -> GpuResult<()> {
    if stop() {
        Err("cancelled".into())
    } else {
        Ok(())
    }
}

fn reserve(
    adapter: &Adapter,
    pct: u32,
    used_bytes: Option<u64>,
    stop: &dyn Fn() -> bool,
) -> GpuResult<Vec<Slab>> {
    let target = adapter.capacity.saturating_mul(u64::from(pct)) / 100;
    let mut limit_bytes = target.min(adapter.headroom()?);
    if !adapter.uma
        && let Some(used) = used_bytes
    {
        // WDDM's budget and CurrentUsage are per-process. A fresh, correctly
        // bound device-wide sample can only reduce this initial allowance.
        limit_bytes = limit_bytes.min(usable_bytes(adapter.capacity, adapter.capacity, used));
    }
    let mut left = limit_bytes / MIB;
    let mut limit = SLAB_MIB;
    let mut slabs = Vec::new();
    while left > 0 {
        cancelled(stop)?;
        let mib = left.min(limit).min(adapter.headroom()? / MIB);
        if mib == 0 {
            break;
        }
        match buffer(&adapter.device, mib * MIB, D3D12_HEAP_TYPE_DEFAULT, true) {
            Ok(weights) => {
                slabs.push(Slab {
                    weights,
                    pages: mib as u32 * PAGES_PER_MIB,
                });
                left -= mib;
            }
            Err(error) => {
                // SAFETY: shrinking allocations must never mask a TDR.
                unsafe { adapter.device.GetDeviceRemovedReason() }.map_err(dx)?;
                if mib == 1 {
                    if slabs.is_empty() {
                        return Err(error);
                    }
                    break;
                }
                limit = mib / 2;
            }
        }
    }
    if slabs.is_empty() {
        return Err("D3D12 budget too small for 512 MiB display reserve".into());
    }
    Ok(slabs)
}

impl Compute {
    pub fn new(luid: &str, vram_pct: u32, stop: &dyn Fn() -> bool) -> GpuResult<Self> {
        Self::new_with_usage(luid, vram_pct, None, stop)
    }

    pub fn new_with_usage(
        luid: &str,
        vram_pct: u32,
        used_bytes: Option<u64>,
        stop: &dyn Fn() -> bool,
    ) -> GpuResult<Self> {
        if !(1..=100).contains(&vram_pct) {
            return Err("VRAM percentage must be 1–100".into());
        }
        cancelled(stop)?;
        let adapter = Adapter::open(luid)?;
        let device = &adapter.device;
        let kernels = Kernels::new(&adapter)?;
        let mut zeros = Staging::new(device, OUTPUT_BYTES, true)?;
        zeros.write(0, &[0; OUTPUT_BYTES]);
        let mut engine = Self {
            queue: Queue::new(device, D3D12_COMMAND_LIST_TYPE_COMPUTE)?,
            kernels,
            upload: Staging::new(device, INPUT_BYTES, true)?,
            zeros,
            readback: Staging::new(device, OUTPUT_BYTES, false)?,
            incoming: buffer(device, INPUT_BYTES as u64, D3D12_HEAP_TYPE_DEFAULT, false)?,
            results: buffer(device, OUTPUT_BYTES as u64, D3D12_HEAP_TYPE_DEFAULT, true)?,
            slabs: reserve(&adapter, vram_pct, used_bytes, stop)?,
        };
        for slot in 0..engine.slabs.len() {
            cancelled(stop)?;
            let seed = 0xdec0_de11_u32 ^ (slot as u32).wrapping_mul(0x9e37_79b9);
            engine.dispatch(slot, Stage::Init, [seed, 0])?;
        }
        Ok(engine)
    }

    pub fn allocated_mib(&self) -> u64 {
        self.slabs
            .iter()
            .map(|s| u64::from(s.pages / PAGES_PER_MIB))
            .sum()
    }

    pub fn fp16(&self) -> bool {
        self.kernels.precision != Precision::Float
    }

    pub fn precision_label(&self) -> &'static str {
        self.kernels.precision.label()
    }

    fn dispatch(&mut self, slot: usize, stage: Stage, args: [u32; 2]) -> GpuResult<u32> {
        let slab = &self.slabs[slot];
        let (kernel, groups) = match stage {
            Stage::Init => (&self.kernels.init, slab.pages),
            Stage::Prefill => (&self.kernels.prefill, slab.pages / 4),
            Stage::Decode => (&self.kernels.decode, slab.pages),
            Stage::Golden => (&self.kernels.golden, 1),
        };
        debug_assert!((1..=slab.pages).contains(&groups) && groups <= 16_384);
        self.queue.submit(Some(kernel), |list| {
            // SAFETY: the signature and constants match all four kernels.
            // Each root descriptor is a GPU address at the start of a live
            // buffer. Dispatch bounds are derived from its slab's page count.
            // Every slab is a whole MiB, hence a multiple of 4 pages.
            unsafe {
                list.SetComputeRootSignature(&self.kernels.root);
                list.SetComputeRoot32BitConstants(0, 2, args.as_ptr().cast(), 0);
                list.SetComputeRootUnorderedAccessView(1, slab.weights.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(2, self.results.GetGPUVirtualAddress());
                list.SetComputeRootShaderResourceView(3, self.incoming.GetGPUVirtualAddress());
                list.Dispatch(groups, 1, 1);
            }
        })?;
        self.queue.wait()?;
        Ok(groups)
    }

    fn send_input(&mut self, values: impl Iterator<Item = f32>) -> GpuResult<()> {
        let mut host = [0u8; INPUT_BYTES];
        for (word, value) in host.as_chunks_mut::<4>().0.iter_mut().zip(values) {
            *word = value.to_le_bytes();
        }
        self.upload.write(0, &host);
        self.queue
            .copy(&self.incoming, &self.upload.resource, 0, INPUT_BYTES as u64)?;
        self.queue.wait()
    }

    fn receive(&mut self, bytes: &mut [u8]) -> GpuResult<()> {
        self.queue.copy(
            &self.readback.resource,
            &self.results,
            0,
            bytes.len() as u64,
        )?;
        self.queue.wait()?;
        self.readback.read(bytes);
        Ok(())
    }

    /// Run one 64-token prefill or single-token decode. A workgroup in
    /// prefill multiplies two 64x64 matrices. Decode consumes all 896
    /// weight words in each page (two half or eight Q4 weights per word).
    /// The optional cancellation gate runs after staging, immediately
    /// before the first command list, to align independent GPU queues.
    pub fn step(
        &mut self,
        prefill: bool,
        use_fp16: bool,
        input: &[f32],
        stop: &dyn Fn() -> bool,
        before_dispatch: &mut dyn FnMut() -> bool,
    ) -> GpuResult<Step> {
        cancelled(stop)?;
        if !input.is_empty() && input.len() != ACTIVATIONS {
            return Err(format!("expected {ACTIVATIONS} activations"));
        }
        let start = Instant::now();
        if input.is_empty() {
            self.send_input((0..ACTIVATIONS).map(|i| ((i * 13 % 257) as f32 - 128.0) / 4096.0))?;
        } else {
            self.send_input(input.iter().copied())?;
        }
        let upload_secs = start.elapsed().as_secs_f64();
        self.queue
            .copy(&self.results, &self.zeros.resource, 0, OUTPUT_BYTES as u64)?;
        self.queue.wait()?;

        let mut flops = 0;
        let mut groups_total = 0;
        let mut max_groups = 0;
        let (stage, ops) = if prefill {
            (Stage::Prefill, 2 * 64 * 64 * 64)
        } else {
            (Stage::Decode, 2 * 896 * if use_fp16 { 2 } else { 8 })
        };
        for slot in 0..self.slabs.len() {
            cancelled(stop)?;
            if slot == 0 && before_dispatch() {
                return Err("cancelled".into());
            }
            let groups = self.dispatch(slot, stage, [0, u32::from(!use_fp16)])?;
            flops += u64::from(groups) * ops;
            groups_total += u64::from(groups);
            max_groups = max_groups.max(groups);
        }

        let mut raw = [0u8; OUTPUT_BYTES];
        let start = Instant::now();
        self.receive(&mut raw)?;
        let readback_secs = start.elapsed().as_secs_f64();
        let (output, invalid) = collect_activations(&raw, max_groups, groups_total);
        Ok(Step {
            flops,
            tokens: if prefill { 64 } else { 1 },
            output,
            invalid,
            upload_secs,
            readback_secs,
        })
    }

    pub fn golden(&mut self) -> GpuResult<Vec<f32>> {
        self.send_input((0..512).map(coefficient))?;
        self.dispatch(0, Stage::Golden, [0, 0])?;
        let mut data = [0u8; 256 * 4];
        self.receive(&mut data)?;
        Ok(data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&x| f32::from_le_bytes(x))
            .collect())
    }
}

fn collect_activations(
    raw: &[u8; OUTPUT_BYTES],
    max_groups: u32,
    groups_total: u64,
) -> (Vec<f32>, bool) {
    let words = raw.as_chunks::<4>().0;
    let mut invalid = words[words.len() - 1] != [0; 4];
    let mut output = vec![0.0; ACTIVATIONS];
    for (i, &word) in words[..max_groups as usize].iter().enumerate() {
        let value = f32::from_le_bytes(word);
        invalid |= !value.is_finite();
        output[i % ACTIVATIONS] += value;
    }
    // Preserve corrupt values in the invalid flag. Avoid feeding a
    // non-finite result into other GPUs when continuing after SDC.
    let scale = 1.0 / groups_total.div_ceil(ACTIVATIONS as u64) as f32;
    for value in &mut output {
        if value.is_finite() {
            *value *= scale;
        } else {
            invalid = true;
            *value = 0.0;
        }
    }
    (output, invalid)
}

// 1..7 keeps all partial sums below 784 and exactly representable in FP16.
fn coefficient(i: usize) -> f32 {
    (1 + (i * 13 + (i >> 2)) % 7) as f32
}

pub fn expected_golden() -> Vec<f32> {
    (0..256)
        .map(|i| {
            let row = i / 16;
            let col = i % 16;
            (0..16)
                .map(|k| coefficient(row * 16 + k) * coefficient(256 + k * 16 + col))
                .sum()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_final_page_or_sticky_bit_never_poison_the_next_gpu() {
        let mut raw = [0u8; OUTPUT_BYTES];
        let last = OUTPUT_BYTES - 8;
        raw[last..last + 4].copy_from_slice(&4f32.to_le_bytes());
        let (values, invalid) = collect_activations(&raw, 16384, 16384);
        assert!(!invalid);
        assert_eq!(values[ACTIVATIONS - 1], 1.0);
        raw[OUTPUT_BYTES - 4] = 1;
        assert!(collect_activations(&raw, 16384, 16384).1);
        raw[OUTPUT_BYTES - 4] = 0;
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            raw[last..last + 4].copy_from_slice(&bad.to_le_bytes());
            let (values, invalid) = collect_activations(&raw, 16384, 16384);
            assert!(invalid);
            assert!(values.iter().all(|x| x.is_finite()));
        }
    }
}
