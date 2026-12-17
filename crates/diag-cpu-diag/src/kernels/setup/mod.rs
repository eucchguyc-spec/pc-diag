//! Memory-only deployment work. The independent image and transaction
//! checks must both pass before one verified block is counted.
mod hive;
mod image;
use core::hint::black_box;

// Offline reference generated using direct associative path lookups, sorted
// committed keys and a bit-at-a-time CRC64-ECMA, without this B-tree.
const EXPECTED: [u64; 4] = [
    0x7739_3f57_9831_c9ea,
    0x5fe6_1f44_b2f2_6f42,
    0x34ac_2db9_0079_babf,
    0xc8ee_c35d_c4d7_a159,
];

pub(crate) struct Deployment {
    image: image::Image,
    hive: hive::Hive,
}

impl Deployment {
    pub(crate) fn new() -> Option<Self> {
        Some(Self {
            image: image::Image::new()?,
            hive: hive::Hive::new()?,
        })
    }

    pub(crate) fn checked(&mut self, iteration: u64) -> Result<(u64, Option<u64>), (u64, u64)> {
        let image_crc = self.image.verify(iteration)?;
        let variant = black_box((image_crc ^ iteration) as usize & 3);
        Ok((EXPECTED[variant], self.hive.transaction(variant)))
    }

    #[cfg(test)]
    pub(crate) fn flip_payload(&mut self, iteration: u64) {
        self.image.flip_next_bit(iteration);
    }
}
