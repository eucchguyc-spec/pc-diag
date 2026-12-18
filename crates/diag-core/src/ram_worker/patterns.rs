//! Deterministic patterns over private allocations. Generators depend only
//! on pass, logical byte offset and round; verification never trusts a copy
//! of the data being checked.
use super::*;
use crate::cache_ops::{get, partial, put, split_read, split_write};
use RamPatternId::*;

const BLOCK: usize = 32 * 1024; // words, 256 KiB between cancellation points
const PULSE: usize = 2048; // 16 KiB
const AA: u64 = 0xAAAA_AAAA_AAAA_AAAA;

#[inline]
fn mix(mut n: u64) -> u64 {
    n = n.wrapping_add(0x9e37_79b9_7f4a_7c15);
    n = (n ^ (n >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    n = (n ^ (n >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    n ^ (n >> 31)
}
#[inline]
fn xor(mut x: u64) -> u64 {
    x ^= x << 13;
    x ^= x >> 7;
    x ^ (x << 17)
}

fn xorshift_sequence(seed: u64, offset: u64) -> impl FnMut(usize) -> u64 {
    // Restart from the same nonzero state for the independent verification
    // stream, including at the tail of unevenly sized worker allocations.
    let mut v = mix(seed ^ offset).max(1);
    move |_| {
        v = xor(v);
        v
    }
}

fn xorshift_sweep(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>, seed: u64) {
    blocks(r, arena, |a, off| {
        fill(r, s, a, xorshift_sequence(seed, off))
    });
    if !r.sync() {
        return;
    }
    blocks(r, arena, |a, off| {
        s.flush(r.cache, a);
        check(r, s, a, off, xorshift_sequence(seed, off));
    });
}

pub(super) fn note(pattern: RamPatternId) -> &'static str {
    match pattern {
        CacheCoherencyContention => "Kept Cached (By Design)",
        RowHammerBestEffort => "Best-effort virtual-address simulation (non-bare-metal)",
        UnalignedStraddling => "Split 64 B lines · unaligned stores",
        ReadWriteTurnaround => "16 KiB write / verify / invert / verify",
        RandomBankConflict => "Virtual permutation · physical bank mapping unknown",
        WalkingOnesZeros => "64 bit positions · both polarities",
        BitFade => "00 / FF / 55-AA / inverted PRNG",
        ByteEnableMask => "Volatile 8 / 16 / 32 bit writes",
        _ => "",
    }
}

pub(super) fn traffic_multiplier(p: RamPatternId) -> f64 {
    match p {
        WalkingOnesZeros => 256.,
        Modulo20 => 59.,
        BitFade => 8.,
        ByteEnableMask => 6.875,
        ReadWriteTurnaround | InverseCheckerboard => 4.,
        RandomBlockMove => 3.,
        UnalignedStraddling => 1.,
        _ => 2.,
    }
}

/// Run one small cancellable range of each worker-owned chunk at a time.
fn blocks(run: &Round<'_>, arena: &mut Arena, mut op: impl FnMut(&mut [u64], u64)) {
    let mut offset = arena.first;
    for chunk in &mut arena.chunks {
        for block in chunk.words().chunks_mut(BLOCK) {
            if run.stopped() {
                return;
            }
            op(block, offset);
            offset += std::mem::size_of_val(block) as u64;
        }
    }
}

fn check(
    r: &Round<'_>,
    s: &mut Stats<'_>,
    a: &[u64],
    base: u64,
    mut expected: impl FnMut(usize) -> u64,
) {
    let mut done = 0;
    for i in 0..a.len() {
        let value = get(a, i);
        let want = expected(i);
        done += 1;
        if value != want {
            s.mismatch(r, a, i * 8, base, want, value);
            if r.stopped() {
                break;
            }
        }
    }
    s.transfer(done * 8);
}

fn fill(r: &Round<'_>, s: &Stats<'_>, a: &mut [u64], f: impl FnMut(usize) -> u64) {
    r.cache.write(a, f);
    s.transfer(std::mem::size_of_val(a));
    if r.strict() {
        s.flush(r.cache, a);
    }
}

fn sweep(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>, value: impl Fn(u64) -> u64) {
    blocks(r, arena, |a, off| {
        fill(r, s, a, |i| value(off / 8 + i as u64));
        if r.pattern == BitFade && !r.strict() {
            s.flush(r.cache, a);
        }
    });
    if !r.sync() {
        return;
    }
    if r.pattern == BitFade && !r.rest() {
        return;
    }
    blocks(r, arena, |a, off| {
        s.flush(r.cache, a);
        check(r, s, a, off, |i| value(off / 8 + i as u64));
    });
    r.sync();
}

fn address(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>) {
    blocks(r, arena, |a, _| {
        let addr = a.as_ptr().addr() as u64;
        fill(r, s, a, |i| addr + i as u64 * 8);
    });
    if !r.sync() {
        return;
    }
    blocks(r, arena, |a, off| {
        s.flush(r.cache, a);
        let addr = a.as_ptr().addr() as u64;
        check(r, s, a, off, |i| addr + i as u64 * 8);
    });
}

fn block_move(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>, seed: u64) {
    const PAGE: usize = 512;
    blocks(r, arena, |a, off| {
        fill(r, s, a, |i| mix(seed ^ (off / 8 + i as u64)))
    });
    if !r.sync() {
        return;
    }
    blocks(r, arena, |a, off| {
        let half = a.len() / 2;
        let (src, dst) = a.split_at_mut(half);
        let pages = half / PAGE;
        let shift = mix(off ^ seed) as usize % pages;
        let source = |i: usize| ((i / PAGE + shift) % pages) * PAGE + i % PAGE;
        s.flush(r.cache, src);
        fill(r, s, dst, |i| get(src, source(i)));
        s.transfer(half * 8);
    });
    if !r.sync() {
        return;
    }
    blocks(r, arena, |a, off| {
        s.flush(r.cache, a);
        let half = a.len() / 2;
        let pages = half / PAGE;
        let shift = mix(off ^ seed) as usize % pages;
        check(r, s, a, off, |i| {
            let j = if i < half {
                i
            } else {
                (((i - half) / PAGE + shift) % pages) * PAGE + i % PAGE
            };
            mix(seed ^ (off / 8 + j as u64))
        });
    });
}

fn modulo(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>, seed: u64) {
    for residue in 0..20 {
        if r.stopped() {
            break;
        }
        let target = mix(seed ^ residue);
        let expected = |i: u64| if i % 20 == residue { target } else { !target };
        blocks(r, arena, |a, off| {
            fill(r, s, a, |i| expected(off / 8 + i as u64))
        });
        if !r.sync() {
            break;
        }
        // Rewrite only aggressor cells. Do not reinitialize a victim before checking.
        blocks(r, arena, |a, off| {
            let base = off / 8;
            let mut n = 0;
            let others = (0..a.len()).filter_map(|i| {
                if (base + i as u64) % 20 == residue {
                    None
                } else {
                    n += 1;
                    Some((i, !target))
                }
            });
            r.cache.scatter(a, others);
            s.transfer(n * 8);
            if r.strict() {
                s.flush(r.cache, a)
            }
        });
        if !r.sync() {
            break;
        }
        blocks(r, arena, |a, off| {
            s.flush(r.cache, a);
            check(r, s, a, off, |i| expected(off / 8 + i as u64));
        });
        if !r.sync() {
            break;
        }
    }
}

fn byte_enable(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>) {
    for width in [1, 2, 4] {
        if r.stopped() {
            return;
        }
        let background = |i: usize| if i & 1 == 0 { AA } else { !AA };
        let lane = |i: usize| i % (8 / width) * width;
        let mask = (1u64 << (width * 8)) - 1;
        blocks(r, arena, |a, _| fill(r, s, a, background));
        if !r.sync() {
            return;
        }
        blocks(r, arena, |a, _| {
            for i in 0..a.len() {
                partial(a, i * 8 + lane(i), width, !background(i));
            }
            s.transfer(a.len() * width);
            // Evict the partial writes immediately in both active modes.
            // Do not let another worker's arrival time determine eviction.
            s.flush(r.cache, a);
        });
        if !r.sync() {
            return;
        }
        blocks(r, arena, |a, off| {
            s.flush(r.cache, a);
            check(r, s, a, off, |i| background(i) ^ (mask << (lane(i) * 8)));
        });
        if !r.sync() {
            return;
        }
    }
}

fn straddling(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>, seed: u64) {
    for start in 60..64 {
        // A page-sized multiple always leaves at least one complete cache line.
        blocks(r, arena, |a, off| {
            let mut n = 0;
            for p in (start..std::mem::size_of_val(a) - 7).step_by(64) {
                split_write(a, p, mix(seed ^ (off + p as u64)));
                n += 1;
            }
            s.transfer(n * 8);
            if r.strict() {
                s.flush(r.cache, a);
            }
        });
        if !r.sync() {
            return;
        }
        blocks(r, arena, |a, off| {
            let mut n = 0;
            for p in (start..std::mem::size_of_val(a) - 7).step_by(64) {
                s.flush_access(r.cache, a, p);
                let value = split_read(a, p);
                n += 1;
                let want = mix(seed ^ (off + p as u64));
                if value != want {
                    s.mismatch(r, a, p, off, want, value);
                    if r.stopped() {
                        break;
                    }
                }
            }
            s.transfer(n * 8);
        });
        if !r.sync() {
            return;
        }
    }
}

// Multiplication by 5 plus an odd increment has full period modulo 2^k.
// Skip out-of-range elements of the containing power of two for odd sizes.
fn permutation(n: usize, seed: u64) -> impl Iterator<Item = usize> {
    let size = n.next_power_of_two();
    let mut pos = seed as usize;
    (0..size).filter_map(move |_| {
        pos = pos.wrapping_mul(5).wrapping_add(0x7f4a7c15) & (size - 1);
        (pos < n).then_some(pos)
    })
}

fn bank(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>, seed: u64) {
    let mut off = arena.first;
    for chunk in &mut arena.chunks {
        if r.stopped() {
            return;
        }
        let a = chunk.words();
        let mut done = 0usize;
        // Permute the entire chunk instead of restarting the LCG in tiny tiles.
        let indices = permutation(a.len(), seed ^ off).take_while(|_| {
            let keep = (!done.is_multiple_of(8192)) || !r.stopped();
            done += usize::from(keep);
            keep
        });
        r.cache
            .scatter(a, indices.map(|i| (i, mix(seed ^ (off / 8 + i as u64)))));
        s.transfer(done * 8);
        if r.stopped() {
            return;
        }
        if r.strict() {
            s.flush(r.cache, a);
        }
        off += std::mem::size_of_val(a) as u64;
    }
    if !r.sync() {
        return;
    }
    let mut off = arena.first;
    for chunk in &mut arena.chunks {
        if r.stopped() {
            return;
        }
        let a = chunk.words();
        s.flush(r.cache, a);
        let mut done = 0usize;
        for i in permutation(a.len(), (!seed) ^ off) {
            if done.is_multiple_of(8192) && r.stopped() {
                break;
            }
            let value = get(a, i);
            let want = mix(seed ^ (off / 8 + i as u64));
            done += 1;
            if value != want {
                s.mismatch(r, a, i * 8, off, want, value);
                if r.stopped() {
                    break;
                }
            }
        }
        s.transfer(done * 8);
        off += std::mem::size_of_val(a) as u64;
    }
}

fn turnaround(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>, seed: u64) {
    if !r.sync() {
        return;
    }
    blocks(r, arena, |a, off| {
        for (sub, buf) in a.chunks_mut(PULSE).enumerate() {
            let base = off / 8 + (sub * PULSE) as u64;
            for polarity in [0, u64::MAX] {
                if r.stopped() {
                    return;
                }
                let expected = |i: usize| mix(seed ^ (base + i as u64)) ^ polarity;
                fill(r, s, buf, expected);
                // Private pulse: SFENCE + MFENCE is local. A global barrier
                // between pulses would serialize the very transitions tested.
                s.flush(r.cache, buf);
                check(r, s, buf, base * 8, expected);
            }
        }
    });
}

fn virtual_retention(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>, seed: u64) {
    // Bounded virtual-page sampling only. There is no physical address
    // discovery, adjacency inference or targeting of memory outside our slice.
    blocks(r, arena, |a, off| {
        fill(r, s, a, |i| mix(seed ^ (off / 8 + i as u64)))
    });
    if !r.sync() {
        return;
    }
    blocks(r, arena, |a, off| {
        // Repeat a short, bounded virtual-page sequence within each block.
        // No physical mapping or bare-metal hammer coverage is claimed.
        for i in (0..a.len()).step_by(512).cycle().take(a.len() / 512 * 4) {
            if r.stopped() {
                return;
            }
            s.flush_access(r.recheck, a, i * 8);
            let value = get(a, i);
            let want = mix(seed ^ (off / 8 + i as u64));
            s.transfer(8);
            if value != want {
                s.mismatch(r, a, i * 8, off, want, value);
            }
        }
        // Finish with a separate integrity pass over the whole allocation.
        s.flush(r.recheck, a);
        check(r, s, a, off, |i| mix(seed ^ (off / 8 + i as u64)));
    });
}

fn cached(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>, worker: usize) {
    // A single shared line of atomic counters is intentionally contended;
    // all ordinary test memory and measurement counters stay worker-private.
    if !r.sync() {
        return;
    }
    let shared = &r.bus.tickets[worker % 8];
    blocks(r, arena, |a, off| {
        for i in 0..a.len() {
            put(a, i, off / 8 + i as u64);
            if i.is_multiple_of(16) {
                shared.fetch_add(1, Ordering::SeqCst);
            }
        }
        s.transfer(std::mem::size_of_val(a));
    });
    if !r.sync() {
        return;
    }
    blocks(r, arena, |a, off| {
        check(r, s, a, off, |i| off / 8 + i as u64)
    });
}

pub(super) fn execute(r: &Round<'_>, arena: &mut Arena, s: &mut Stats<'_>, worker: usize) {
    let seed = mix(u64::from(r.pass) ^ 0xb341_5926_abc8_ef07);
    match r.pattern {
        AddressInAddress => address(r, arena, s),
        WalkingOnesZeros => {
            for bit in 0..64 {
                for invert in [0, u64::MAX] {
                    if r.stopped() {
                        return;
                    }
                    sweep(r, arena, s, |i| {
                        (1u64.rotate_left((i as u32).wrapping_add(bit))) ^ invert
                    });
                }
            }
        }
        InverseCheckerboard => {
            for mask in [AA, !AA] {
                sweep(r, arena, s, |i| if i & 1 == 0 { mask } else { !mask })
            }
        }
        RandomBlockMove => block_move(r, arena, s, seed),
        Xorshift64Prng => xorshift_sweep(r, arena, s, seed),
        RandomSeq64 => sweep(r, arena, s, |i| mix(seed ^ i)),
        RandomSeq128 => sweep(r, arena, s, |i| {
            let pair = mix(seed ^ (i >> 1));
            if i & 1 == 0 {
                pair
            } else {
                mix(pair.rotate_left(31) ^ !seed)
            }
        }),
        Modulo20 => modulo(r, arena, s, seed),
        BitFade => {
            for n in 0..4 {
                if r.stopped() {
                    return;
                }
                sweep(r, arena, s, |i| match n {
                    0 => 0,
                    1 => u64::MAX,
                    2 => {
                        if i & 1 == 0 {
                            AA
                        } else {
                            !AA
                        }
                    }
                    _ => !xor(seed ^ i),
                })
            }
        }
        ByteEnableMask => byte_enable(r, arena, s),
        CacheCoherencyContention => cached(r, arena, s, worker),
        RandomBankConflict => bank(r, arena, s, seed),
        UnalignedStraddling => straddling(r, arena, s, seed),
        ReadWriteTurnaround => turnaround(r, arena, s, seed),
        RowHammerBestEffort => virtual_retention(r, arena, s, seed),
    }
}

#[test]
fn bank_visit_is_a_permutation_even_for_partial_extents() {
    for n in [1, 13, 512, 98304] {
        let mut seen = permutation(n, 12).collect::<Vec<_>>();
        seen.sort_unstable();
        assert_eq!(seen, (0..n).collect::<Vec<_>>());
    }
}
