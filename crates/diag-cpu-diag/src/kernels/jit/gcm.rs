//! NIST AES-GCM, 128-bit key, Example #2 (512-bit plaintext, no AAD).
//! https://csrc.nist.gov/CSRC/media/Projects/Cryptographic-Standards-and-Guidelines/documents/examples/AES_GCM.pdf
//! Public test vector only. The worker cannot supply keys, messages or tags.
use std::hint::black_box;
use windows::{
    Win32::{
        Foundation::{NTSTATUS, STATUS_AUTH_TAG_MISMATCH, STATUS_SUCCESS},
        Security::Cryptography::{
            BCRYPT_AES_GCM_ALG_HANDLE, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO,
            BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION, BCRYPT_KEY_HANDLE, BCryptDecrypt,
            BCryptGenerateSymmetricKey,
        },
    },
    core::Owned,
};

const KEY: [u8; 16] = 0xfeffe9928665731c6d6a8f9467308308_u128.to_be_bytes();
const IV: [u8; 12] = [
    0xca, 0xfe, 0xba, 0xbe, 0xfa, 0xce, 0xdb, 0xad, 0xde, 0xca, 0xf8, 0x88,
];
const TAG: [u8; 16] = 0x4d5c2af327cd64a62cf35abd2ba6fab4_u128.to_be_bytes();
const CIPHER: [[u8; 16]; 4] = [
    0x42831ec2217774244b7221b784d0d49c_u128.to_be_bytes(),
    0xe3aa212f2c02a4e035c17e2329aca12e_u128.to_be_bytes(),
    0x21d514b25466931c7d8f6a5aac84aa05_u128.to_be_bytes(),
    0x1ba30b396a0aac973d58e091473f5985_u128.to_be_bytes(),
];
const PLAIN: [[u8; 16]; 4] = [
    0xd9313225f88406e5a55909c5aff5269a_u128.to_be_bytes(),
    0x86a7a9531534f7da2e4c303d8a318a72_u128.to_be_bytes(),
    0x1c3c0c95956809532fcf0e2449a6b525_u128.to_be_bytes(),
    0xb16aedf5aa0de657ba637b391aafd255_u128.to_be_bytes(),
];

pub(super) struct Gcm(Owned<BCRYPT_KEY_HANDLE>);

impl Gcm {
    pub(super) fn new() -> Option<Self> {
        let mut raw = BCRYPT_KEY_HANDLE::default();
        // SAFETY: the Windows 10+ CNG algorithm pseudo-handle is borrowed.
        // The 16-byte secret is static. A null key-object buffer delegates
        // key allocation and deallocation entirely to CNG.
        let status = unsafe {
            BCryptGenerateSymmetricKey(BCRYPT_AES_GCM_ALG_HANDLE, &mut raw, None, &KEY, 0)
        };
        if status != STATUS_SUCCESS || raw.is_invalid() {
            return None;
        }
        // SAFETY: a successful call transfers exactly one non-null key to
        // this worker. Owned invokes BCryptDestroyKey when the worker exits.
        Some(Self(unsafe { Owned::new(raw) }))
    }

    pub(super) fn known_answer(&self) -> Option<bool> {
        match self.verify(TAG) {
            Ok(exact) => Some(exact),
            Err(STATUS_AUTH_TAG_MISMATCH) => Some(false),
            Err(_) => None,
        }
    }

    fn verify(&self, mut tag: [u8; 16]) -> Result<bool, NTSTATUS> {
        let mut iv = IV;
        let mut output = [0u8; 64];
        let mut written = 0;
        let mut info = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
            cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
            dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
            pbNonce: iv.as_mut_ptr(),
            cbNonce: iv.len() as u32,
            pbTag: tag.as_mut_ptr(),
            cbTag: tag.len() as u32,
            ..Default::default()
        };
        // SAFETY: authenticated, one-shot GCM with a live key and no chaining
        // or padding. Nonce, tag, SDK descriptor, ciphertext and output are
        // initialized, disjoint and live throughout the synchronous call.
        let status = unsafe {
            BCryptDecrypt(
                *self.0,
                Some(black_box(CIPHER.as_flattened())),
                Some((&raw mut info).cast()),
                None,
                Some(&mut output),
                &mut written,
                Default::default(),
            )
        };
        if status != STATUS_SUCCESS {
            return Err(status);
        }
        Ok(
            written as usize == output.len()
                && black_box(output).as_slice() == PLAIN.as_flattened(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nist_gcm_decrypt_rejects_a_modified_tag_and_reuses_the_key() {
        let gcm = Gcm::new().unwrap();
        assert_eq!(gcm.known_answer(), Some(true));
        let mut invalid = TAG;
        invalid[8] ^= 1;
        assert_eq!(gcm.verify(invalid), Err(STATUS_AUTH_TAG_MISMATCH));
        assert_eq!(gcm.known_answer(), Some(true));
    }
}
