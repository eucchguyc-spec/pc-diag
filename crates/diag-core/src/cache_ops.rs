//! Only this module dereferences pointers in the RAM engine. Every writer
//! owns a disjoint region. NT buffers are drained on this thread before
//! returning, including when a pattern generator unwinds.
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheCaps {
    pub line_size: usize,
    pub has_flush: bool,
    pub has_clflushopt: bool,
    pub has_sse2: bool,
    pub has_avx: bool,
}

impl CacheCaps {
    pub fn detect() -> Self {
        static CAPS: OnceLock<CacheCaps> = OnceLock::new();
        *CAPS.get_or_init(|| {
            #[cfg(target_arch = "x86_64")]
            {
                let regs = __cpuid(1);
                let line = (((regs.ebx >> 8) & 0xff) * 8) as usize;
                Self {
                    line_size: checked_line(line),
                    has_flush: regs.edx & (1 << 19) != 0,
                    // Stable Rust rejects simd_x86_clflushopt and the target
                    // feature. This flag describes a usable path, not CPUID.
                    has_clflushopt: false,
                    has_sse2: is_x86_feature_detected!("sse2"),
                    has_avx: is_x86_feature_detected!("avx"),
                }
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                Self {
                    line_size: 64,
                    ..Self::default()
                }
            }
        })
    }
}

fn checked_line(size: usize) -> usize {
    if (32..=256).contains(&size) && size.is_power_of_two() {
        size
    } else {
        64
    }
}

/// The first and last touched lines are inclusive. Overflowing ranges
/// are clipped to the end of address space rather than wrapping to zero.
pub fn cache_line_flush_offsets(
    byte_offset: usize,
    byte_len: usize,
    line_size: usize,
) -> impl Iterator<Item = usize> {
    let line = checked_line(line_size);
    let mask = !(line - 1);
    let first = byte_offset & mask;
    let last = byte_offset.saturating_add(byte_len.saturating_sub(1)) & mask;
    std::iter::successors((byte_len > 0).then_some(first), move |start| {
        start.checked_add(line).filter(|v| *v <= last)
    })
}

#[derive(Clone, Copy)]
pub(crate) struct Path {
    caps: CacheCaps,
    pub active: bool,
}

impl Path {
    pub fn new(enabled: bool) -> Self {
        let caps = CacheCaps::detect();
        Self {
            active: enabled && caps.has_flush && caps.has_sse2,
            caps,
        }
    }
    pub fn line_size(self) -> usize {
        self.caps.line_size
    }
    pub fn write_label(self) -> &'static str {
        if !self.active {
            "Volatile"
        } else if self.caps.has_avx {
            "AVX-256 NT (_mm256_stream_si256)"
        } else {
            "SSE2-128 NT (_mm_stream_si128)"
        }
    }

    /// Whole cache lines are written by one owner. Odd trailing words are
    /// volatile stores and participate in the same later batch flush.
    pub fn write(self, words: &mut [u64], mut generate: impl FnMut(usize) -> u64) {
        let mut written = 0;
        #[cfg(target_arch = "x86_64")]
        if self.active {
            if self.caps.has_avx && words.as_ptr().addr().is_multiple_of(32) {
                written = words.len() / 4 * 4;
                // SAFETY: OS-enabled AVX, exclusive 32-byte aligned complete
                // vectors. No reader of this region can run until the fence.
                unsafe { stream_write_256_chunk(&mut words[..written], &mut generate) };
            } else if self.caps.has_sse2 && words.as_ptr().addr().is_multiple_of(16) {
                written = words.len() / 2 * 2;
                // SAFETY: SSE2 detected, aligned pairs and exclusive borrow.
                unsafe { stream_write_128_chunk(&mut words[..written], &mut generate) };
            }
        }
        for i in written..words.len() {
            put(words, i, generate(i));
        }
    }

    /// Generate a stream of distinct indices. Never read a destination word
    /// through the generator before the final SFENCE.
    pub fn scatter(self, words: &mut [u64], items: impl Iterator<Item = (usize, u64)>) {
        #[cfg(target_arch = "x86_64")]
        if self.active {
            // SAFETY: Path is constructible only after runtime detection,
            // every element is bounds-checked and naturally aligned.
            unsafe { stream_write_u64(words, items) };
            return;
        }
        for (i, v) in items {
            put(words, i, v)
        }
    }

    /// Batch all touched lines. Offset is relative to the slice, whose base
    /// need not match a cache line (for instance the second half of a block).
    pub fn flush_range(self, words: &[u64], offset: usize, len: usize) {
        if !self.active || len == 0 {
            return;
        }
        let bytes = std::mem::size_of_val(words);
        assert!(offset <= bytes && len <= bytes - offset);
        #[cfg(target_arch = "x86_64")]
        {
            let base = words.as_ptr().cast::<u8>();
            let misalignment = base.addr() & (self.caps.line_size - 1);
            for line in cache_line_flush_offsets(misalignment + offset, len, self.caps.line_size) {
                // SAFETY: CLFSH detected. The first intersected line can
                // begin before the slice, so issue its flush at base instead.
                unsafe { _mm_clflush(base.add(line.saturating_sub(misalignment))) };
            }
            drain_wc_buffers();
            // SAFETY: x86_64 always has SSE2. All flushes precede verification.
            unsafe { _mm_mfence() };
        }
    }

    pub fn flush_single_access(self, words: &[u64], offset: usize, access_len: usize) {
        self.flush_range(words, offset, access_len)
    }
}

#[cfg(target_arch = "x86_64")]
fn drain_wc_buffers() {
    // SAFETY: SSE2 is part of the x86_64 baseline.
    unsafe { _mm_sfence() }
}
#[cfg(target_arch = "x86_64")]
struct Drain;
#[cfg(target_arch = "x86_64")]
impl Drop for Drain {
    fn drop(&mut self) {
        drain_wc_buffers()
    }
}

/// # Safety
/// Caller must have enabled AVX including OS register state. The exclusive
/// destination must start at a 32-byte boundary and contain complete vectors.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn stream_write_256_chunk(words: &mut [u64], f: &mut impl FnMut(usize) -> u64) {
    assert!(words.as_ptr().addr().is_multiple_of(32) && words.len().is_multiple_of(4));
    let _drain = Drain;
    let ptr = words.as_mut_ptr();
    for i in (0..words.len()).step_by(4) {
        let v = [f(i), f(i + 1), f(i + 2), f(i + 3)];
        // SAFETY: v holds 32 initialized bytes. Each complete, aligned
        // destination is in-bounds and written only once before _drain.
        unsafe { _mm256_stream_si256(ptr.add(i).cast(), _mm256_loadu_si256(v.as_ptr().cast())) }
    }
}

/// # Safety
/// SSE2 must be available. Exclusive destination is 16-byte aligned and
/// contains an even number of words. The generator cannot alias the buffer.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
#[inline(never)]
unsafe fn stream_write_128_chunk(words: &mut [u64], f: &mut impl FnMut(usize) -> u64) {
    assert!(words.as_ptr().addr().is_multiple_of(16) && words.len().is_multiple_of(2));
    let _drain = Drain;
    let ptr = words.as_mut_ptr();
    for i in (0..words.len()).step_by(2) {
        let v = [f(i), f(i + 1)];
        // SAFETY: v contains 16 bytes; i is an even, in-range pair index.
        unsafe { _mm_stream_si128(ptr.add(i).cast(), _mm_loadu_si128(v.as_ptr().cast())) }
    }
}

/// # Safety
/// SSE2 must be enabled. The exclusively borrowed words must be aligned
/// for u64 and must not be read before the drain on this thread.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn stream_write_u64(words: &mut [u64], items: impl Iterator<Item = (usize, u64)>) {
    assert!(words.as_ptr().is_aligned());
    let _drain = Drain;
    let ptr = words.as_mut_ptr();
    for (i, value) in items {
        assert!(i < words.len());
        // SAFETY: bounds and alignment established above. No other owner.
        unsafe { _mm_stream_si64(ptr.add(i).cast(), value as i64) }
    }
}

#[inline]
pub(crate) fn get(words: &[u64], index: usize) -> u64 {
    // SAFETY: indexing validates the initialized, naturally aligned word.
    unsafe { std::ptr::read_volatile(&words[index]) }
}
#[inline]
pub(crate) fn put(words: &mut [u64], index: usize, v: u64) {
    // SAFETY: indexing selects one exclusively borrowed, aligned word.
    unsafe { std::ptr::write_volatile(&mut words[index], v) }
}

pub(crate) fn partial(words: &mut [u64], offset: usize, width: usize, v: u64) {
    assert!(
        matches!(width, 1 | 2 | 4)
            && offset.is_multiple_of(width)
            && offset
                .checked_add(width)
                .is_some_and(|end| end <= std::mem::size_of_val(words))
    );
    let ptr = words.as_mut_ptr().cast::<u8>();
    // SAFETY: checked extent and alignment above. Integer data permits
    // all bit patterns. No simultaneous word or byte references exist.
    unsafe {
        let p = ptr.add(offset);
        match width {
            1 => p.write_volatile(v as u8),
            2 => p.cast::<u16>().write_volatile(v as u16),
            _ => p.cast::<u32>().write_volatile(v as u32),
        }
    }
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Split(u64);

pub(crate) fn split_read(words: &[u64], offset: usize) -> u64 {
    assert!(
        offset
            .checked_add(8)
            .is_some_and(|end| end <= std::mem::size_of_val(words))
    );
    // SAFETY: Split has alignment one, size eight, no padding or invalid
    // bit patterns. Copy its field by value, never take an unaligned reference.
    unsafe {
        words
            .as_ptr()
            .cast::<u8>()
            .add(offset)
            .cast::<Split>()
            .read_volatile()
            .0
    }
}

pub(crate) fn split_write(words: &mut [u64], offset: usize, v: u64) {
    assert!(
        offset
            .checked_add(8)
            .is_some_and(|end| end <= std::mem::size_of_val(words))
    );
    // SAFETY: the range is fully in-bounds and exclusively borrowed. This
    // operation explicitly accepts a pointer crossing a natural word boundary.
    unsafe {
        words
            .as_mut_ptr()
            .cast::<u8>()
            .add(offset)
            .cast::<u64>()
            .write_unaligned(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_lines_and_overflow() {
        let lines = |at, n| cache_line_flush_offsets(at, n, 64).collect::<Vec<_>>();
        assert!(lines(0, 0).is_empty());
        assert_eq!(lines(0, 64), [0]);
        assert_eq!(lines(64, 128), [64, 128]);
        assert_eq!(lines(60, 8), [0, 64]);
        assert_eq!(lines(69, 3), [64]);
        assert_eq!(lines(usize::MAX, 8), [usize::MAX & !63]);
        assert_eq!(
            cache_line_flush_offsets(31, 2, 32).collect::<Vec<_>>(),
            [0, 32]
        );
        assert_eq!(checked_line(12), 64);
    }
    #[test]
    fn tails_and_cross_line_access_preserve_guards() {
        #[repr(align(64))]
        struct Aligned([u64; 32]);
        let mut storage = Aligned([u64::MAX; 32]);
        let path = Path::new(true);
        for first in [0, 1, 2] {
            storage.0.fill(u64::MAX);
            path.write(&mut storage.0[first..first + 13], |i| i as u64);
            path.flush_range(&storage.0, first * 8, 13 * 8);
            assert!(storage.0[..first].iter().all(|v| *v == u64::MAX));
            assert!(storage.0[first + 13..].iter().all(|v| *v == u64::MAX));
            assert_eq!(get(&storage.0, first + 12), 12);
        }
        for at in 60..64 {
            split_write(&mut storage.0, at, 0x1122334455667788);
            path.flush_single_access(&storage.0, at, 8);
            assert_eq!(split_read(&storage.0, at), 0x1122334455667788);
        }
    }
}
