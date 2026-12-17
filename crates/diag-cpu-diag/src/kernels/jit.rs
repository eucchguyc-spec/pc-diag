//! A closed, deterministic parsing/decryption fixture. Fixed RFC 8439 and NIST
//! test inputs only; no caller-provided key, code execution or network access.
#[cfg(windows)]
mod gcm;
use super::{Digest, black_box};
use serde_json::Value;

pub(super) const EXPECTED: [u64; 4] = [
    0x865d85c196352a5e,
    0xf82c9484103fce38,
    0xe7d11f5cf39c3ecb,
    0x3c22d7849519022c,
];

fn round(s: &mut [u32; 16], ids: [usize; 4]) {
    let [ia, ib, ic, id] = ids;
    let [mut a, mut b, mut c, mut d] = ids.map(|i| s[i]);
    for (high, low) in [(16, 12), (8, 7)] {
        a = a.wrapping_add(b);
        d = (a ^ d).rotate_left(high);
        c = c.wrapping_add(d);
        b = (c ^ b).rotate_left(low);
    }
    s[ia] = a;
    s[ib] = b;
    s[ic] = c;
    s[id] = d;
}

fn block(counter: u32) -> [u32; 16] {
    // RFC 8439 §2.3.2. Use the counter supplied by this synthetic record.
    let initial = black_box([
        0x61707865, 0x3320646e, 0x79622d32, 0x6b206574, 0x03020100, 0x07060504, 0x0b0a0908,
        0x0f0e0d0c, 0x13121110, 0x17161514, 0x1b1a1918, 0x1f1e1d1c, counter, 0x09000000,
        0x4a000000, 0,
    ]);
    let mut state = initial;
    for _ in 0..10 {
        for skew in 0..2 {
            for column in 0..4 {
                round(
                    &mut state,
                    std::array::from_fn(|r| 4 * r + (column + r * skew) % 4),
                );
            }
        }
    }
    std::array::from_fn(|i| state[i].wrapping_add(initial[i]))
}

fn apply(bytes: &mut [u8], start: u32) {
    for (i, data) in bytes.chunks_mut(64).enumerate() {
        let words = block(start.wrapping_add(i as u32));
        for (byte, key) in data
            .iter_mut()
            .zip(words.into_iter().flat_map(u32::to_le_bytes))
        {
            *byte ^= key;
        }
    }
}

const RECORDS: usize = 12;
const DEPTH: usize = 48;
fn base(n: usize) -> u32 {
    (1 + n * 16) as u32
}

fn encoded(n: usize) -> Vec<u8> {
    let mut json = (701 + n).to_string();
    for i in 0..DEPTH {
        json = format!(
            "[{},{json},{}]",
            (i + 5 * n) % 3,
            (97 * i + 31 * n) % 127 + 1
        );
    }
    let mut bytes = json.into_bytes();
    apply(&mut bytes, base(n));
    bytes
}

fn evaluate(mut expr: &Value) -> Option<u64> {
    let mut code = [(0u64, 0u64); DEPTH];
    // Decode the nested expression tree to a tiny instruction stream.
    for op in code.iter_mut().rev() {
        let [tag, subtree, imm] = expr.as_array()?.as_slice() else {
            return None;
        };
        *op = (tag.as_u64()?, imm.as_u64()?);
        expr = subtree;
    }
    let mut reg = expr.as_u64()?;
    for (op, imm) in black_box(code) {
        reg = match op {
            0 => reg.wrapping_add(imm),
            1 => reg.rotate_left((imm as u32) & 63),
            2 => reg.wrapping_mul(imm | 1),
            _ => return None,
        };
    }
    Some(reg)
}

pub(super) struct Scripts {
    encrypted: [Vec<u8>; 4 * RECORDS],
    #[cfg(windows)]
    gcm: Option<gcm::Gcm>,
}
impl Scripts {
    pub(super) fn new() -> Self {
        Self {
            encrypted: std::array::from_fn(encoded),
            #[cfg(windows)]
            gcm: gcm::Gcm::new(),
        }
    }
    pub(super) fn available(&self) -> bool {
        #[cfg(windows)]
        {
            self.gcm.is_some()
        }
        #[cfg(not(windows))]
        {
            true
        }
    }
    pub(super) fn interpret(&mut self, seed: usize) -> Option<u64> {
        let mut crc = Digest::default();
        for (n, script) in self
            .encrypted
            .iter()
            .enumerate()
            .skip(seed * RECORDS)
            .take(RECORDS)
        {
            // Check the entire AES plaintext and authentication tag for each
            // record, independently of the ChaCha/AST stream's CRC.
            #[cfg(windows)]
            match self.gcm.as_ref()?.known_answer() {
                Some(true) => {}
                Some(false) => return None,
                None => {
                    // A provider failure must surface as Unavailable. Never
                    // count it as a mismatched authenticated plaintext.
                    self.gcm = None;
                    return None;
                }
            }
            let mut bytes = black_box(script).clone();
            // Verify both sides: an identical fault in encryption and
            // decryption must not cancel itself out of the final digest.
            crc.bytes(&bytes);
            apply(&mut bytes, base(n));
            crc.bytes(&bytes);
            let tree: Value = serde_json::from_slice(&bytes).ok()?;
            crc.word(evaluate(&tree)?);
        }
        Some(crc.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chacha20_rfc8439_section_2_3_2() {
        assert_eq!(
            &block(1)[..4],
            &[0xe4e7f110, 0x15593bd1, 0x1fdd0f50, 0xc47120a3]
        );
    }
}
