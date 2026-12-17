/// CRC-64/ECMA-182, normal polynomial, initial and final XOR both zero.
#[derive(Default)]
pub(crate) struct Digest(pub(crate) u64);
impl Digest {
    pub(crate) fn bytes(&mut self, bytes: &[u8]) {
        const TABLE: [u64; 256] = {
            let mut t = [0; 256];
            let mut i = 0;
            while i < 256 {
                let mut x = (i as u64) << 56;
                let mut b = 0;
                while b < 8 {
                    x = if x >> 63 == 1 {
                        (x << 1) ^ 0x42f0_e1eb_a9ea_3693
                    } else {
                        x << 1
                    };
                    b += 1;
                }
                t[i] = x;
                i += 1;
            }
            t
        };
        for &b in bytes {
            let i = ((self.0 >> 56) as u8) ^ b;
            self.0 = (self.0 << 8) ^ TABLE[usize::from(i)];
        }
    }
    pub(crate) fn word(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }
}

/// SplitMix64, reset at each fixed fixture. All serialized words use LE.
pub(crate) struct Sequence(pub(crate) u64);
impl Sequence {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut n = self.0;
        n = (n ^ (n >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        n = (n ^ (n >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        n ^ (n >> 31)
    }
    pub(crate) fn fill(&mut self, bytes: &mut [u8]) {
        for block in bytes.as_chunks_mut::<8>().0 {
            block.copy_from_slice(&self.next().to_le_bytes());
        }
    }
}
