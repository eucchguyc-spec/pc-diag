//! Compact in-memory LZ77 fixture with a fixed canonical Huffman alphabet.
//! The independent reference hashes the uncompressed, seeded dictionary.
use super::{Digest, Sequence, black_box};
pub(super) const ARCHIVE: [u64; 4] = [
    0x8dffe4826f52298d,
    0x55849af28ca826a0,
    0xf3b3a007949a4636,
    0x1c79e00978b88bba,
];
pub(super) const SHADER: [u64; 4] = [
    0xffa8ac6f1e07c972,
    0x44a75cb5afa8e6ce,
    0x4f9879fa4bfc3310,
    0x3cafa2184ddbbbd6,
];

#[derive(Default)]
struct Writer {
    data: Vec<u8>,
    offset: usize,
}
impl Writer {
    fn put(&mut self, x: usize, count: usize) {
        for i in 0..count {
            if self.offset & 7 == 0 {
                self.data.push(0);
            }
            self.data[self.offset >> 3] |= (((x >> i) & 1) << (self.offset & 7)) as u8;
            self.offset += 1;
        }
    }
}

fn pack(seed: usize, window: usize) -> Vec<u8> {
    let mut data = vec![0; window * 16];
    Sequence(seed as u64).fill(&mut data[..window]);
    for i in window..data.len() {
        // Periodic changes interrupt long dictionary matches.
        data[i] = data[i % window] ^ if i % 509 == 0 { (i / window) as u8 } else { 0 };
    }
    let mut dst = Writer::default();
    let mut i = 0;
    while i < data.len() {
        let mut len = 0;
        if i >= window {
            while len < 135 && i + len < data.len() && data[i + len - window] == data[i + len] {
                len += 1;
            }
        }
        if len >= 8 {
            dst.put(0, 1);
            dst.put(len - 8, 7);
            dst.put(window - 1, 12);
            i += len;
        } else if i < window {
            dst.put(1, 2);
            for &byte in &data[i..i + 16] {
                dst.put(usize::from(byte), 8);
            }
            i += 16;
        } else if len >= 4 {
            dst.put(3, 3);
            dst.put(len - 4, 2);
            dst.put(window - 1, 12);
            i += len;
        } else {
            dst.put(7, 3);
            dst.put(usize::from(data[i]), 8);
            i += 1;
        }
    }
    dst.data.extend([0u8; 4]); // padding for fixed width lookahead
    dst.data
}

struct Bits<'a> {
    data: &'a [u8],
    position: usize,
}
impl Bits<'_> {
    fn bits(&self, count: usize) -> Option<usize> {
        let bytes = self.data.get(self.position >> 3..)?.first_chunk::<4>()?;
        let word = u32::from_le_bytes(*bytes) >> (self.position & 7);
        Some(word as usize & ((1 << count) - 1))
    }
    fn take(&mut self, count: usize) -> Option<usize> {
        let v = self.bits(count)?;
        self.position += count;
        Some(v)
    }
}

// Prefix lookup in LSB-first stream. Each entry stores (code, bit count).
const CODES: [(u8, usize); 8] = [
    (0, 1),
    (1, 2),
    (0, 1),
    (2, 3),
    (0, 1),
    (1, 2),
    (0, 1),
    (3, 3),
];

fn unpack(data: &[u8], out: &mut [u8]) -> Option<()> {
    let mut src = Bits { data, position: 0 };
    let mut at = 0;
    while at < out.len() {
        let (token, bits) = CODES[src.bits(3)?];
        src.position += bits;
        match token {
            0 | 2 => {
                let len = if token == 0 {
                    8 + src.take(7)?
                } else {
                    4 + src.take(2)?
                };
                let distance = 1 + src.take(12)?;
                if distance > at || at + len > out.len() {
                    return None;
                }
                // Forward byte copies also support overlapping matches.
                for _ in 0..len {
                    out[at] = out[at - distance];
                    at += 1;
                }
            }
            _ => {
                let len = if token == 1 { 16 } else { 1 };
                for byte in out.get_mut(at..at + len)? {
                    *byte = src.take(8)? as u8;
                }
                at += len;
            }
        }
    }
    Some(())
}

pub(super) struct Stream {
    packed: [Vec<u8>; 4],
    scratch: Vec<u8>,
}
impl Stream {
    pub(super) fn new(window: usize) -> Self {
        Self {
            packed: std::array::from_fn(|n| pack(n, window)),
            scratch: vec![0; window * 16],
        }
    }
    pub(super) fn archive(&mut self, index: usize) -> Option<u64> {
        unpack(black_box(&self.packed[index]), &mut self.scratch)?;
        let mut crc = Digest::default();
        crc.bytes(black_box(&self.scratch));
        Some(crc.0)
    }
    pub(super) fn shader(&mut self, index: usize) -> Option<u64> {
        unpack(black_box(&self.packed[index]), &mut self.scratch)?;
        // Each opcode encodes a 4x4 matrix of small signed coefficients.
        // Pointer order is swapped on odd opcodes. Walk the expression tree
        // iteratively with the parent opcode as the right transform.
        let nodes = self
            .scratch
            .as_chunks::<8>()
            .0
            .iter()
            .copied()
            .map(u64::from_le_bytes)
            .collect::<Vec<_>>();
        let mut stack = vec![(0usize, 0x889a_b7c6_d5e4_f321_u64)];
        let mut crc = Digest::default();
        while let Some((id, parent)) = stack.pop() {
            let Some(&op) = nodes.get(id) else { continue };
            let child = 2 * id + 1;
            let swap = (op & 1) as usize;
            stack.push((child + 1 - swap, op));
            stack.push((child + swap, op));
            let matrix = |word: u64| {
                std::array::from_fn::<_, 16, _>(|n| ((word >> (4 * n)) & 15) as f32 - 8.)
            };
            let (a, b) = (matrix(op), matrix(parent));
            let mut pixels = [0f32; 16];
            for r in 0..4 {
                for c in 0..4 {
                    for k in 0..4 {
                        pixels[4 * r + c] += a[4 * r + k] * b[4 * k + c];
                    }
                }
            }
            crc.word(op);
            for x in black_box(pixels) {
                crc.bytes(&x.to_bits().to_le_bytes());
            }
        }
        Some(crc.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corrupted_literal_stays_decodable_but_fails_the_independent_crc() {
        let mut stream = Stream::new(4096);
        // The first two bits encode a 16-byte literal run. Flip one
        // payload bit, leaving the prefix and offsets intact.
        stream.packed[0][0] ^= 4;
        let bad = stream.archive(0).unwrap();
        assert_ne!(bad, ARCHIVE[0]);
        stream.packed[0][0] ^= 4;
        assert_eq!(stream.archive(0), Some(ARCHIVE[0]));
    }
    #[test]
    fn lz_decodes_the_independent_window_and_rejects_invalid_offsets() {
        let packed = pack(3, 4096);
        let mut plain = vec![0u8; 65536];
        assert!(packed.len() * 8 < plain.len());
        unpack(&packed, &mut plain).unwrap();
        let mut seed = [0; 4096];
        Sequence(3).fill(&mut seed);
        for (i, &b) in plain.iter().enumerate() {
            let mask = if i % 509 == 0 { (i / 4096) as u8 } else { 0 };
            assert_eq!(b, seed[i % 4096] ^ mask);
        }
        assert_eq!(unpack(&[0; 4], &mut plain), None);
        assert_eq!(unpack(&packed[..50], &mut plain), None);
    }
}
