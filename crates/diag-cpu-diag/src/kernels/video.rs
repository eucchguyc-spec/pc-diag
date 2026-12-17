//! A frame of sixteen 16x16 luma blocks. Each block alternates the wide
//! residual/SAD/Hadamard path with scalar integer DCT and adaptive binary
//! arithmetic packing. This synthetic stream is not a container format.
use super::{Digest, Sequence, black_box};
pub(super) const EXPECTED: [u64; 4] = [
    0xe7e0e1b8ec74cf28,
    0xea0930829c276297,
    0x93481d4c73e69cb4,
    0x169e1c1c5d28be0c,
];

type Tile = [[i16; 16]; 16];
fn hadamard([a, b, c, d]: [i16; 4]) -> [i16; 4] {
    [a + b + c + d, a - b + c - d, a + b - c - d, a - b - c + d]
}
fn satd(vertical: &Tile) -> u64 {
    let mut total = 0u64;
    for row in vertical {
        for &part in row.as_chunks::<4>().0 {
            for v in hadamard(part) {
                total += u64::from(v.unsigned_abs());
            }
        }
    }
    total / 2
}

fn scalar(a: &[u8; 256], b: &[u8; 256]) -> (Tile, u64, u64) {
    let mut tile = [[0i16; 16]; 16];
    let mut h = tile;
    let mut sad = 0;
    for i in 0..256 {
        tile[i / 16][i % 16] = i16::from(a[i]) - i16::from(b[i]);
        sad += u64::from(a[i].abs_diff(b[i]));
    }
    for y in (0..16).step_by(4) {
        for x in 0..16 {
            let col = hadamard(std::array::from_fn(|i| tile[y + i][x]));
            for i in 0..4 {
                h[y + i][x] = col[i];
            }
        }
    }
    (tile, sad, satd(&h))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn wide(a: &[u8; 256], b: &[u8; 256]) -> (Tile, u64, u64) {
    use std::arch::x86_64::*;
    let mut tile = [[0i16; 16]; 16];
    let mut h = tile;
    let mut totals = [0u64; 4];
    // SAFETY: loop bounds cover eight disjoint 32-byte and sixteen 16-byte
    // input spans. Each output row and the totals are exactly 32 bytes.
    // All operations touching memory explicitly permit unaligned addresses.
    unsafe {
        let mut sad = _mm256_setzero_si256();
        for i in (0..256).step_by(32) {
            let src = _mm256_loadu_si256(a.as_ptr().add(i).cast());
            let dst = _mm256_loadu_si256(b.as_ptr().add(i).cast());
            sad = _mm256_add_epi64(sad, _mm256_sad_epu8(src, dst));
        }
        _mm256_storeu_si256(totals.as_mut_ptr().cast(), sad);
        for y in (0..16).step_by(4) {
            let mut diff = [_mm256_setzero_si256(); 4];
            for (i, d) in diff.iter_mut().enumerate() {
                let j = (y + i) * 16;
                let src = _mm256_cvtepu8_epi16(_mm_loadu_si128(a.as_ptr().add(j).cast()));
                let dst = _mm256_cvtepu8_epi16(_mm_loadu_si128(b.as_ptr().add(j).cast()));
                *d = _mm256_sub_epi16(src, dst);
                _mm256_storeu_si256(tile[y + i].as_mut_ptr().cast(), *d);
            }
            let [a, b, c, d] = diff;
            let (p, q) = (_mm256_add_epi16(a, b), _mm256_sub_epi16(a, b));
            let (r, s) = (_mm256_add_epi16(c, d), _mm256_sub_epi16(c, d));
            let rows = [
                _mm256_add_epi16(p, r),
                _mm256_add_epi16(q, s),
                _mm256_sub_epi16(p, r),
                _mm256_sub_epi16(q, s),
            ];
            for (i, row) in rows.into_iter().enumerate() {
                _mm256_storeu_si256(h[y + i].as_mut_ptr().cast(), row);
            }
        }
    }
    (tile, totals.iter().sum(), satd(&h))
}

fn residual(a: &[u8; 256], b: &[u8; 256], _accelerate: bool) -> (Tile, u64, u64) {
    #[cfg(target_arch = "x86_64")]
    if _accelerate && is_x86_feature_detected!("avx2") {
        // SAFETY: the current worker's CPU and OS support AVX2.
        return unsafe { wide(a, b) };
    }
    scalar(a, b)
}

fn dct([a, b, c, d]: [i16; 4]) -> [i16; 4] {
    let (u, v, x, y) = (a + d, b + c, a - d, b - c);
    [u + v, 2 * x + y, u - v, x - 2 * y]
}

/// Context-adaptive binary arithmetic coder with per-bin probability states.
/// E1/E2 output and E3 pending complements keep a normalized 16-bit interval.
struct Coder {
    low: u32,
    high: u32,
    pending: usize,
    prob_zero: [u32; 11],
    bytes: Vec<u8>,
    bits: usize,
}
impl Coder {
    fn new() -> Self {
        Self {
            low: 0,
            high: 65535,
            pending: 0,
            prob_zero: [128; 11],
            bytes: Vec::with_capacity(400),
            bits: 0,
        }
    }
    fn commit(&mut self, bit: bool) {
        for i in 0..=self.pending {
            if self.bits & 7 == 0 {
                self.bytes.push(0);
            }
            self.bytes[self.bits / 8] |= u8::from(bit ^ (i != 0)) << (7 - self.bits % 8);
            self.bits += 1;
        }
        self.pending = 0;
    }
    fn bin(&mut self, ctx: usize, one: bool) {
        let p = &mut self.prob_zero[ctx];
        let mid = self.low + (((1 + self.high - self.low) * *p) >> 8);
        if one {
            self.low = mid;
            *p -= *p >> 4;
        } else {
            self.high = mid - 1;
            *p += (256 - *p) >> 4;
        }
        loop {
            let base = if self.high < 32768 {
                self.commit(false);
                0
            } else if self.low >= 32768 {
                self.commit(true);
                32768
            } else if self.low >= 16384 && self.high < 49152 {
                self.pending += 1;
                16384
            } else {
                break;
            };
            self.low = (self.low - base) * 2;
            self.high = (self.high - base) * 2 + 1;
        }
    }
    fn code(&mut self, x: i16) {
        // The transform bound is 6*6*255 = 9180, so nine bits suffice.
        let q = (x.unsigned_abs() + 16) >> 5;
        self.bin(0, q != 0);
        if q != 0 {
            self.bin(1, x < 0);
            for i in (0..9).rev() {
                self.bin(i + 2, q & (1 << i) != 0);
            }
        }
    }
    fn finish(&mut self, digest: &mut Digest) {
        self.pending += 1;
        self.commit(self.low >= 16384);
        digest.word(self.bits as u64);
        digest.bytes(&self.bytes);
    }
}

fn encode(tile: &Tile, crc: &mut Digest) {
    let mut coder = Coder::new();
    for rows in tile.as_chunks::<4>().0 {
        for x in (0..16).step_by(4) {
            let tmp = rows.map(|row| dct(std::array::from_fn(|i| row[x + i])));
            for column in 0..4 {
                let t = dct(tmp.map(|v| v[column]));
                for coeff in t {
                    coder.code(coeff);
                }
            }
        }
    }
    coder.finish(crc);
}

pub(super) fn run(seed: usize, accelerate: bool) -> u64 {
    let mut source = Sequence(black_box(seed as u64));
    let mut crc = Digest::default();
    let (mut a, mut b) = ([0u8; 256], [0u8; 256]);
    for _ in 0..16 {
        source.fill(&mut a);
        source.fill(&mut b);
        let (tile, sad, transformed) = residual(black_box(&a), black_box(&b), accelerate);
        crc.word(sad);
        crc.word(transformed);
        encode(black_box(&tile), &mut crc);
    }
    crc.0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extreme_residuals_keep_all_lanes_and_signs() {
        let black = [0; 256];
        let white = [255; 256];
        for (a, b, expected) in [(&black, &white, -255), (&white, &black, 255)] {
            let actual = residual(a, b, true);
            assert_eq!(actual, scalar(a, b));
            assert_eq!(actual.0, [[expected; 16]; 16]);
            assert_eq!(actual.1, 256 * 255);
            assert_eq!(actual.2, 256 * 255 / 2);
        }
    }
}
