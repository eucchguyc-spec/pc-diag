//! Eight independent, normalized lanes. Scale and bias are dyadic fractions;
//! each lane uses a single fused rounding on both supported CPU paths.
//! A scalar reference rounded each exact multiply-add once to binary32;
//! unsigned polynomial state absorbs the resulting IEEE bits every round.
use super::{Digest, Sequence, black_box};
pub(super) const EXPECTED: [u64; 4] = [
    0xedf709a32bffa0c5,
    0x3985fab5e5854e0a,
    0x35cb6ad2bc03f546,
    0x10195a548afee5e7,
];

fn scalar(y: [f32; 8], word: [u32; 8]) -> [f32; 8] {
    std::array::from_fn(|i| {
        let a = (8192 + (word[i] & 8191)) as f32 / 16384.;
        let b = (((word[i] >> 13) & 8191) as i32 - 4096) as f32 / 32.;
        y[i].mul_add(a, b)
    })
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn fused(y: [f32; 8], word: [u32; 8]) -> [f32; 8] {
    use std::arch::x86_64::*;
    let mut out = [0.; 8];
    // SAFETY: arrays contain exactly 32 bytes each, remain live and do
    // not overlap, and the intrinsics accept unaligned memory.
    unsafe {
        let x = _mm256_loadu_si256(word.as_ptr().cast());
        let mask = _mm256_set1_epi32(8191);
        let a = _mm256_add_epi32(_mm256_and_si256(mask, x), _mm256_set1_epi32(8192));
        let b = _mm256_sub_epi32(
            _mm256_and_si256(mask, _mm256_srli_epi32::<13>(x)),
            _mm256_set1_epi32(4096),
        );
        let a = _mm256_mul_ps(_mm256_cvtepi32_ps(a), _mm256_set1_ps(1. / 16384.));
        let b = _mm256_mul_ps(_mm256_cvtepi32_ps(b), _mm256_set1_ps(1. / 32.));
        let next = _mm256_fmadd_ps(_mm256_loadu_ps(y.as_ptr()), a, b);
        _mm256_storeu_ps(out.as_mut_ptr(), next);
    }
    out
}

pub(super) fn run(seed: usize, accelerate: bool) -> u64 {
    let mut seq = Sequence(black_box(seed as u64));
    let mut x: [u64; 8] = std::array::from_fn(|_| seq.next());
    let mut y = [1.; 8];
    let mut crc = Digest::default();
    for round in 0..1024 {
        let salt = seq.next();
        let word = std::array::from_fn(|i| {
            let v = x[i] ^ salt;
            x[i] = if v & 0x20000 != 0 {
                v.wrapping_mul(v | 1).wrapping_add(v.rotate_left(21))
            } else {
                v.wrapping_mul(0x2545_f491_4f6c_dd1d)
                    .wrapping_sub(v.rotate_right(13))
            };
            (x[i] ^ (x[i] >> 32)) as u32
        });
        #[cfg(target_arch = "x86_64")]
        {
            y = if accelerate && is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")
            {
                // SAFETY: both target features were checked in this worker.
                unsafe { fused(y, word) }
            } else {
                scalar(y, word)
            };
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let _ = accelerate;
            y = scalar(y, word);
        }
        for (state, lane) in x.iter_mut().zip(y) {
            *state ^= u64::from(lane.to_bits());
            if round & 15 == 15 {
                crc.word(*state);
            }
        }
    }
    crc.0
}
