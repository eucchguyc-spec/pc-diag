//! Synthetic deployment image. Each independent restart point uses the
//! same 32 MiB preset dictionary, like an already restored extent. A 64 KiB
//! compressed block expands to 256 KiB, so even a short pulse is checked.
//! No WIM parser, file path, hardware access or allocation in the hot loop.
use super::super::{Digest, Sequence};
use alloc::vec::Vec;
use core::hint::black_box;

const DICTIONARY: usize = 32 << 20;
const IMAGE: usize = 32 << 20;
const BLOCK: usize = 64 << 10;
const OUTPUT: usize = 4 * BLOCK;
const PACKET: usize = 16;
const BLOCKS: usize = IMAGE / BLOCK;

pub(super) struct Image {
    packed: Vec<u8>,
    // The dictionary prefix never changes. All near and far matches read
    // from that prefix or from bytes already produced in this same block.
    history: Vec<u8>,
    #[cfg(test)]
    flip: Option<usize>,
}

fn buffer(len: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).ok()?;
    bytes.resize(len, 0);
    Some(bytes)
}

// Canonical Huffman lengths for the packet's 4:2:1:1 frequencies. LSB-first
// codes are 0, 01, 011 and 111 respectively, followed by the payload bits.
#[derive(Clone, Copy)]
enum Token {
    Far,
    Repeat,
    Near,
    Literal,
}

fn encode(packed: &mut [u8]) {
    use Token::*;
    const ORDER: [Token; 8] = [Far, Far, Repeat, Far, Near, Far, Repeat, Literal];
    let mut rng = Sequence(0x5359_5354_454d_0025);
    for (i, out) in packed.as_chunks_mut::<PACKET>().0.iter_mut().enumerate() {
        let mut bits = u128::from(rng.next()) | (u128::from(rng.next()) << 64);
        // Permute each packet. End a block with a literal for an isolated
        // one-bit corruption test that cannot change subsequent matches.
        let rotation = if (i + 1).is_multiple_of(BLOCK / PACKET) {
            0
        } else {
            (bits >> 120) as usize & 7
        };
        let mut packet = 0u128;
        let mut at = 0;
        for j in 0..8 {
            let (code, width, count) = match ORDER[(rotation + j) & 7] {
                Far => (0u128, 1, 20),
                Repeat => (1, 2, 2),
                Near => (3, 3, 14),
                Literal => (7, 3, 16),
            };
            let value = bits & ((1u128 << count) - 1);
            packet |= (code | (value << width)) << at;
            bits >>= count;
            at += width + count;
        }
        debug_assert_eq!(at, 128);
        out.copy_from_slice(&packet.to_le_bytes());
    }
}

fn restore(block: &[u8], history: &mut [u8]) -> Option<u64> {
    use Token::*;
    // The next three bits index a replicated-prefix lookup table.
    const LOOKUP: [(Token, usize); 8] = [
        (Far, 1),
        (Repeat, 2),
        (Far, 1),
        (Near, 3),
        (Far, 1),
        (Repeat, 2),
        (Far, 1),
        (Literal, 3),
    ];
    if block.len() != BLOCK || history.len() != DICTIONARY + OUTPUT {
        return None;
    }
    let mut recent = [1usize << 20, 5 << 20, 11 << 20, 19 << 20];
    let mut at = DICTIONARY;
    for bytes in block.as_chunks::<PACKET>().0 {
        let mut word = u128::from_le_bytes(*bytes);
        let end = at + 64;
        let mut consumed = 0;
        for _ in 0..8 {
            let (symbol, width) = LOOKUP[word as usize & 7];
            word >>= width;
            consumed += width;
            let (length, distance, count) = match symbol {
                Far => {
                    // Aligned distances of 32 bytes through 32 MiB. Save the
                    // actual distance so repeats advance with the output cursor.
                    let distance = ((word as usize & 0x0f_ffff) + 1) << 5;
                    recent.rotate_right(1);
                    recent[0] = distance;
                    (8, distance, 20)
                }
                Repeat => {
                    let slot = word as usize & 3;
                    recent[..=slot].rotate_right(1);
                    (8, recent[0], 2)
                }
                Near => (14, (word as usize & 0x3fff) + 16, 14),
                Literal => {
                    if at + 2 > end {
                        return None;
                    }
                    history[at..at + 2].copy_from_slice(&(word as u16).to_le_bytes());
                    at += 2;
                    word >>= 16;
                    consumed += 16;
                    continue;
                }
            };
            word >>= count;
            consumed += count;
            if at + length > end {
                return None;
            }
            let src = at.checked_sub(distance)?;
            history.copy_within(src..src + length, at);
            at += length;
        }
        if consumed != 128 || at != end {
            return None;
        }
    }
    let mut hash = Digest::default();
    hash.bytes(black_box(&history[DICTIONARY..]));
    Some(hash.0)
}

impl Image {
    pub(super) fn new() -> Option<Self> {
        let mut history = buffer(DICTIONARY + OUTPUT)?;
        Sequence(0xe5d1_11a9_77c0_dab1).fill(&mut history[..DICTIONARY]);
        let mut packed = buffer(IMAGE)?;
        encode(&mut packed);
        Some(Self {
            packed,
            history,
            #[cfg(test)]
            flip: None,
        })
    }

    fn index(iteration: u64) -> usize {
        (iteration % BLOCKS as u64) as usize
    }

    #[inline(never)]
    pub(super) fn verify(&mut self, iteration: u64) -> Result<u64, (u64, u64)> {
        let index = Self::index(black_box(iteration));
        let block = &mut self.packed[index * BLOCK..(index + 1) * BLOCK];
        #[cfg(test)]
        let corrupt = self.flip == Some(index);
        #[cfg(test)]
        if corrupt {
            block[BLOCK - 1] ^= 0x80;
        }
        let actual = black_box(restore(black_box(block), &mut self.history)).unwrap_or(0);
        #[cfg(test)]
        if corrupt {
            block[BLOCK - 1] ^= 0x80;
            self.flip = None;
        }
        let expected = black_box(CRC[index]);
        if actual == expected {
            Ok(actual)
        } else {
            Err((expected, actual))
        }
    }

    #[cfg(test)]
    pub(super) fn flip_next_bit(&mut self, iteration: u64) {
        self.flip = Some(Self::index(iteration));
    }
}

// Independent known answers from the raw (unencoded) symbol stream.
// The offline oracle indexed SplitMix64 by absolute word address and copied
// one byte at a time from a virtual output history. It did not pack the
// stream or call restore(). Non-reflected CRC64-ECMA, initial/final XOR 0.
#[rustfmt::skip]
const CRC: [u64; BLOCKS] = [
    0xed32537fbe920c37, 0xe871879cdcc28d89, 0x4c047bb0add73d2f, 0xda9a2db6f9ed0a07,
    0x96b6753f6735b0f3, 0x75f8227352a30083, 0xe1a5dc5da27b16fc, 0xa7d6c254e28b5860,
    0xf8c271b7b68f9516, 0x6c2d0061c235295d, 0xbd31e419e3a153d6, 0x15fda3c21d9af97a,
    0x0aa935d4a0f0ce46, 0x6d689451ffe6fb35, 0x7ca20a1d9ed6dc65, 0x81459a8cd9a8ae9a,
    0xf28dcb44d93e6fcb, 0x410fbaf827fbcb41, 0x517617cafe292c6e, 0xc9760670e59e0c20,
    0xa2dde597bc1d84fd, 0x492cefa215badeb7, 0xce259a2ca87bb3b2, 0x83d9a1170f7f165e,
    0xc93b87489f0b7887, 0xe729bf05c3c3af56, 0xf990561d06155bb2, 0x2a4bd2d44eb132c0,
    0xcbb7a356fa17b4fb, 0xca539766dc7ffbcf, 0x1e0664975466ff44, 0x49301a797cb3c1cf,
    0xe08ac58fec4019c4, 0x7fd57f6b7837b726, 0xd39e6cbe252a0638, 0xd342ada4fd7f3f3c,
    0x852b1dad1fc84fe9, 0xcd601636644090f2, 0x2096dd8492805aea, 0x4626feec68fb3fd8,
    0x048467f081774e40, 0x4549c8e3154ef64a, 0x6e4f511423e17874, 0xa66097500d474738,
    0xeaadc856c8ea85b5, 0xcc88b223f719c3c1, 0x6c9cfdb3535c857d, 0x9ee31b3d22ca9f7a,
    0xa1705e38ad6f204b, 0xb413dad385df4ff1, 0x0974934adfec19a3, 0x9065c94e58925f5b,
    0x110435437dd38751, 0x3973c4b3a7c47745, 0x820b10537942dfd2, 0x03cd9dda22efbc26,
    0x751a18c57b6f9364, 0xa7f5ff3fb3234c4a, 0xcb644dbde04b34b7, 0x7a42db015fbcd46c,
    0xfddc4964e3ef6269, 0x3c58197620083dba, 0x6bbe4a19fd086134, 0xeaf9b61a59b231cc,
    0xe82d2516c6bbe8b3, 0x8f08513f56d903cb, 0x990251cf18ff2289, 0xa9ace1ae6c8f2537,
    0x49077b94868406e4, 0x2c1b3827687d4edd, 0xc9bfc33a4d758fac, 0xb573fd37ddf56b6d,
    0xfa1c95e682b9169f, 0xae96648232f3c500, 0x7966309909f16832, 0x373bc9b1c06b8b8e,
    0x6d2d1861a85c581d, 0xdaba6bb568a971c9, 0x9277faac33837dfb, 0x49f8791a9aa76150,
    0xb04666df40ec28f6, 0x4e0998441b8ad36e, 0x02f8c52d354c10f3, 0x6ce2630b0c2bde7d,
    0xeed385b4f62ade12, 0x6aade2d1fa786ad4, 0xc05f14194b531237, 0x1fdd66235bdd12a5,
    0xee2ce8a56b9317a1, 0xf1026bb75daeb39b, 0x8d7f584516c4d648, 0x0ca1a09021149c58,
    0x91312686dc4295aa, 0x1d54071712f5b71a, 0x30c2e0d73c8d2971, 0xa11ce399b5b9e35e,
    0xeb6216b5a13a54b1, 0x8f4d2d764ceb344e, 0x432378b7ace8a7ac, 0x0aa66f8da9182827,
    0x873eaf960755b2a8, 0x07a603d34302711b, 0xb75d52d01bbf1a3d, 0xf3bc0c1cce0041bf,
    0x582f70a997787425, 0xff81ed6b3d7dde73, 0xf48a99c02e092674, 0xed80bbe73ae61454,
    0x5e2380cb6933d816, 0x9e0787adc87a881c, 0x43ed89c3f95ff7a8, 0xa4b8f10588bf401c,
    0x7a96b4c864130314, 0x13a6a2b6f8a0ca9f, 0x31fa39d775f981dc, 0xa58e469a1dae6620,
    0xcc6477f1b6b71c2b, 0xd5fdcc324d1b6682, 0x0040c5ba171e56e4, 0xdcab4297abd588f2,
    0xa58a352fd071dfba, 0xe5be2da772779e1c, 0x3718d3b08225dd49, 0x11ab97d1c4e614b0,
    0x8ff223f260a605fb, 0x63280d3fc92deca4, 0x0de18cb0592812d6, 0xa05995b0f030584a,
    0x0f9f783124d8f9e4, 0x1097c138655ec79a, 0x11bd67b4174c34d1, 0xc820aa21461ea0b3,
    0x601a42b2f65b5755, 0x17f130337646f475, 0x6f0d43bce1761d89, 0x3beede5bfbdacc06,
    0xb2611b17b8568f64, 0xf92455f9bb0837a8, 0xb2bc58bb0f96f78c, 0x3b94e4918440c73e,
    0x29e8b91d5cc0c696, 0xf3054f3086f5524a, 0xa095e791e1b3dfc6, 0xd960d4eea58bb626,
    0xa66fb1145aff1bb5, 0x0ce261eca407e9ad, 0xa4a25e002d8b4d36, 0x46af78e25cd41f40,
    0x552f424f7b694bb0, 0x91bc0785839aae3d, 0x30c76f3146a5f281, 0x94c02445fb03a3a2,
    0x72dc4d644c55167b, 0x5a3df5451b35b74d, 0x9dee0d8c5fe0bd66, 0x6365bb81a8d3b043,
    0x530177f2092bad8d, 0x7404107202d048d3, 0x875d3471fe5f3bf7, 0xd53c3c05a68f036b,
    0x4e405133a4d46b2e, 0x5abd0d5f2fa0aa16, 0x40e916f52133bd15, 0x181e99c1a16ec27c,
    0xdab64dafba7583a3, 0x44f56ba0594f11a6, 0x35fbdfe8c59b1aef, 0x3a9a7e5d8332ff89,
    0xd129bbbbb14a600d, 0x2279fd31788481c6, 0xc9c3b57e3743fd4a, 0xfd322d1cbc8b9454,
    0xc1aa789b92c44774, 0xdbb1b4086c81ca27, 0x3f632f24767d0eb5, 0x0143a395acd4bbf8,
    0x42208766cc5166fa, 0x5bedd3aae74687f1, 0xde66c35599ddc4f4, 0xb2f30fbfdc0358ce,
    0x941270a140c7e378, 0x746d96ab530a0f1e, 0x7ad046227aab4f6c, 0xacf74fc853f0e948,
    0x2eb06a3b5506ea20, 0x6180909a2ad91c80, 0x8528ea9a8804ed4c, 0x5cacabfc20abe27c,
    0xcfe30cb2dec2b335, 0x4cf21bca033b5818, 0x0bb04e21442249fc, 0xf86176077e57ff92,
    0x20c6358ab1f18179, 0xfcaf3a368416684b, 0x292f43f1fe5d8859, 0xf6f5e4c1b32526a2,
    0xea43312b03194ba0, 0xaba909076856feed, 0xaa069c5a463b65cf, 0xe2b3ceb760cbab8a,
    0x3f24643c1008be0c, 0xfacf46a3946fc286, 0x2a363c5817680f48, 0x29c5c4e315304b19,
    0x9617f1ccf031f65e, 0x80149987209d0eff, 0xa3b2723532770889, 0xa79a015ea663a8bf,
    0xcb7f38975236663a, 0x0e5181fef98adf30, 0x54c19bd7ad9d4641, 0x6d5baad1b9e28124,
    0x54a3fb45d4972871, 0x00c9ff5c667b6ea6, 0x94d88d82c323b377, 0x848f82f4eb577dd2,
    0xe4148b28694c1e04, 0x8a019fd2e7e84ce9, 0xa98a94c8946b18af, 0x33b9a3e6ace9c778,
    0x1156bb70344e9008, 0xa5ee2ccc3e40da49, 0x78a5b3d208726f3f, 0x77382c5ae72f3ad7,
    0xfb17d8d89c9d12c4, 0x9ab703d9465b9ef4, 0xc84589f277447a3c, 0xe771ea0430a4533d,
    0x0a33acb15b8bd65c, 0x2e6d4277e0226424, 0x69cf7290a3e0ba21, 0x7c5a8030c90a5046,
    0x6d269a7ec2d49e01, 0xb9739048d6191e51, 0xe57d96561143d10e, 0x68dd122ad790753d,
    0xad8fc3e6b70398db, 0x52e0fe709a8cda66, 0x881aadbc72fb82c6, 0xa32e97d21a5d895e,
    0x400d551a79427ab7, 0x5f0a45daf7b7c9df, 0xeb9d9cab7f2955af, 0xdc3fea3ee2f3bc3a,
    0x1a015b8a32ff6340, 0x239609fbee959324, 0xf3ca5a901f18df9e, 0x204619d248e1492e,
    0x986a1fde9c92469b, 0x827b68c8e2f82ff1, 0xd6b40d03677c31df, 0x089547babb0d1a3b,
    0x1d36950d4a58bafe, 0x7c07998d3310f8f7, 0xade0fe16c0170d28, 0x5d2172385f0bb182,
    0x20e78f2a0cb2de31, 0x66d9ea24f535de25, 0xa4d9695dfa5473c4, 0xf2600a1046b22a0f,
    0x6b8ed3ce53bc44c8, 0xdae3a5f4a78adeea, 0x38359ec13cd3aa7e, 0x19154aef0903d7e3,
    0x03373ba74eb67eb2, 0x89a5b0fd7b7668cd, 0x5c2c8df61664782f, 0x8069ef8475229b4d,
    0x0c78d3cf3fce482e, 0x42788932e46f3264, 0x8a27e51e13fcab71, 0x42b300f9b9435b95,
    0x0b37c31de1eb75a5, 0x61fafd340b2bcee4, 0x1040a1528276062b, 0x7b93e4acbb3f1fb9,
    0x7ebbb10b7c83cfcc, 0xc35b986f143ef29d, 0xb57d5363bc16a886, 0xf810eae99a07783d,
    0x5afa41e8ee32a2ed, 0xd44c9c132bf2573d, 0x42ca190e25c0f955, 0x2e719c68f621bdb6,
    0xe63c047d0b468d71, 0x414593cecb345b45, 0x7c05cef86c0bbd8b, 0xa65776b520bd6554,
    0x6d89ba956bb137ea, 0xf1ccc8f3f01fcdab, 0x724704d7e3d6c646, 0x3a2927d8cf9be781,
    0xf045d432a244a0a3, 0x0931ff712ca73ec6, 0x3372eaab59321067, 0x038a00d3908f9a19,
    0xf1fb87e54b8b7d0a, 0x8686d4b511e9226e, 0x52f8b26ded5f3bdb, 0xeafb55b9cfbca79c,
    0xf7d011b56661674c, 0xe407eb1f5f92e5e7, 0xc75b274bfab4944e, 0x834b13d3c8446430,
    0x28faea82440ae03e, 0xa6beb412f6662c92, 0x754f51dbdfc4e275, 0x1eee60578d6ee4f4,
    0xa7b4ba9b95dadf3f, 0x689e54c778932fd3, 0x445bdff2bcf9add0, 0x8c15e0b6568d4e0f,
    0x6da0f4a781e5d54e, 0x5b7dbba06c8ca81f, 0xa1e82253d7e873f6, 0xe40d464618037e9f,
    0x4f73ac4f86b71c52, 0xa93dd19f3f67053d, 0xfd9c71ce5888f94a, 0x9d4232dca52db6b8,
    0x5df58e1f34993f33, 0xac268380eb9c66a3, 0x3ad2e5d1d5478b42, 0x60735004ce1408e5,
    0xe3108bad586d8090, 0x87fbccd74cc57f74, 0xcc2d549ca41d1de9, 0x2cd1c03bf7e2b16f,
    0x3afda8c36105ac8e, 0xb03f3de667d121f0, 0xaad14163da620066, 0x9a252739ed5f1876,
    0x60466914612e52a7, 0x62be9d8ea9987672, 0x349f80c2c9d62d9b, 0xdede1e13844f2bdb,
    0xbe79393748799ae2, 0x09193f2a09f02e92, 0x512f805f9e04082b, 0x82829e85f502f28a,
    0x76fb94c3f2a21e1d, 0x44300116cf6bf738, 0xf3efbe2dc78d6b9f, 0x8e099f6e77b9e33d,
    0x14b744045236efdc, 0xb7c9eb87e0d73474, 0x463dc84bcbbfef86, 0x201f0b04fbeb4ca3,
    0x445e1fecb9b37a12, 0x404b7680c38018b7, 0xab787422c6a59f04, 0x5c7410adb25f4cb5,
    0xa9b7e5b30ac00c94, 0x41b3c6e90289dfac, 0x27a563d3240e09fe, 0x84ff930b9ee91f56,
    0x53a158a15afb6582, 0x0430613efa652f8b, 0x6d8b1412613fe8df, 0xeea0396309e3295b,
    0x5065d056232c1e67, 0xac05371d9b3a74a7, 0xf94e169870b8a18f, 0x9a7d6487ab53e3e3,
    0x68f41986e95db9b1, 0x56d5cca257eac10d, 0xad79183030d47204, 0xf5d3b3cf10ece15e,
    0xb1b9a610cc494591, 0x865ebff470c48180, 0xa352040e02aa2011, 0xfd9bbf2b9d057923,
    0xa69355807a62326e, 0x2ae9860e70dab4bf, 0x80073550f9b0dabb, 0x470e70d77de1323b,
    0xe2508711cdc2e918, 0xa47ff0417da14826, 0x01d51d658316be82, 0x79e42177d7dcc7d8,
    0x448b14fe6ed16b2d, 0x3effabc55f9cb1dd, 0xffbcbda54b30ac0b, 0xd5737b5fb3a31cc3,
    0x19b8719cf5c19f77, 0x80b562346a38d31a, 0x62e53706dde3be5a, 0x7f1e16f792ee85f0,
    0xcf2897613bcfc5ee, 0x7178bd6230c6e020, 0x6822ac06cd25c7fa, 0x8fb01c0848df3ba2,
    0xd900ef88f5961fba, 0xcd27c72275b4aa76, 0x6c091bb516b4b40c, 0x6dba7e6710d59816,
    0x0c9af8db5eb6c0b6, 0x9f54b5b41724c869, 0x6394daf2c73ab788, 0xc29848a23dca239e,
    0xc724fb897870ab68, 0x30ec6be4ab50a803, 0x8d70ab2b3e28a706, 0x5d7b8c9fd6403ee8,
    0xf18ab246ec017b27, 0x6abe973c1f7909a8, 0x4e1f4592242e4416, 0xa934a83e38bf472e,
    0xe8d131056c582d14, 0xc8b0389fb08c2d24, 0xb35b831fa44733ba, 0xfee279629a40b5e1,
    0x57bd801896525d55, 0x9eba97ed42b41eda, 0x03691c78efa178d9, 0x365df71edecf313a,
    0xd455806d3d0796fb, 0xd8a610c0fa0fc0a9, 0x3f5a12857b7c7a4b, 0x17b6efa2aba46081,
    0x69c31303c81e8b40, 0x6b670da3d80653a7, 0x395e5b0a670c0c59, 0xea0ed9e43897def6,
    0x6a4fe67924932519, 0x19338dcebc18dedc, 0xa56bc6b375a1da74, 0x2f6bcd07d69ad5b2,
    0x844a1bcf4806124b, 0xe9da0b7763e8c182, 0xd3c7fe97c8751749, 0x26ca772ebd8f9a82,
    0x429a0dbfba4032cd, 0x8cf0bc83d3b50aa5, 0x7c5d21073a8be9aa, 0x92a464e177d4ab7b,
    0x11210daeef4e0ba1, 0x18e2a86b028ea0a1, 0x19270df43887d290, 0xb3d425fe544e1527,
    0x2df5769fc7da0727, 0x141b8b71461d7ba7, 0x315d8ec096b3310a, 0x2ab8495ffca7f731,
    0x328c6cd7ba4383e4, 0x1ad066804bcd1f36, 0x1aff906f190b7219, 0x9b6a6df75c5e3f12,
    0xf1c8478c1bf853f5, 0x9eeb522b2de0ffec, 0x2fc56facb5c8adae, 0xe2fb98c07bf64005,
    0x24d089a1a75f7905, 0xaa82f34121311996, 0x5ab9d9a210589dc6, 0xb21518140ee765bc,
    0xb628b4a09df7a98c, 0xc7eded03fa8a35f4, 0xf32c53215625e3ae, 0x9505cd6614c002f0,
    0xe50167e1ffa7851a, 0x8c7b44ede2cd27b9, 0xabe51d1d12ee1f15, 0xcd3138d075b83b8d,
    0xc55ddd9ef7873adb, 0xe6453b568101085c, 0x19e9bcd4a6656a4b, 0xb72b77c4edca40d1,
    0xbea86a3f7458ba10, 0x1650342d3cfaf095, 0x8ec5088b4bdeae79, 0xf8a73851f660b4be,
    0x4464acb26d7e8645, 0x538247333d323480, 0xf8062ea9d60c2268, 0x0bb104c27ca7891f,
    0x52cb429986b5bdce, 0x5817192a0de9dd70, 0x2d44c783be89cccf, 0x4b590e693bbaacbd,
    0x0f0eddbfed13110b, 0x2c5c975434512276, 0x9f8f8d4287803517, 0xd971fdd79e6e0de7,
    0x4680e832ff1ae1f8, 0x3d373858419ff655, 0xeb7cf45c980c1a30, 0xe016c623a8b64e81,
    0xab1eaec483a6e006, 0xb460177116684829, 0x83d0aafa1716e62a, 0xff40e09f853b81c0,
    0x25d10d346b100f8f, 0x283a4e3ad3361722, 0x20cb585cb7dba2c8, 0x040ae99307f0798e,
    0x9381226590cdf07d, 0xb1707005421ef32a, 0x3a3b4fc7cbcf25ff, 0xf04b0550ec65e0be,
    0xe879083326050f38, 0x9f0ee8d06a49e9b8, 0xcf5b21e3cac3f6ae, 0xc562f88ad2bb8e7c,
    0x2abe8622b1afdd27, 0xb6684a68a81e94ab, 0xf638b3c7c35290aa, 0xf6b70d944dde0eb3,
    0x74f097cdad119f75, 0x2f090369adb77a67, 0x88ad08a7398457f8, 0x498fcfb77ad4bce9,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_image_is_seekable_and_a_real_literal_bit_flip_is_detected() {
        let mut image = Image::new().unwrap();
        assert_eq!(image.packed.len(), 32 * 1024 * 1024);
        assert_eq!(image.history.len(), DICTIONARY + OUTPUT);
        let buffers = (image.packed.as_ptr(), image.history.as_ptr());
        for i in [0, 511, 254, 17, 512, u64::MAX] {
            assert_eq!(image.verify(i), Ok(CRC[Image::index(i)]));
        }
        image.flip_next_bit(17);
        let (expected, actual) = image.verify(17).unwrap_err();
        assert_eq!(expected, CRC[17]);
        assert_ne!(actual, 0);
        assert_ne!(expected, actual);
        assert_eq!(image.verify(17), Ok(expected));
        assert_eq!(buffers, (image.packed.as_ptr(), image.history.as_ptr()));
        image.packed[..PACKET].fill(0xff);
        assert_eq!(image.verify(0), Err((CRC[0], 0)));
    }

    // Running the full 128 MiB expansion in the optimized suite keeps
    // ordinary debug builds quick while validating all pinned answers.
    #[test]
    #[cfg(not(debug_assertions))]
    fn entire_deployment_image_matches_offline_answers() {
        let mut image = Image::new().unwrap();
        let mut aggregate = Digest::default();
        for i in 0..BLOCKS {
            aggregate.word(image.verify(i as u64).unwrap());
        }
        assert_eq!(aggregate.0, 0x39c3_4003_d29a_00ca);
    }
}
