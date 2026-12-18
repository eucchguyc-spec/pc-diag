//! Both channels authenticate the exact original bytes with the embedded key.
//! The app archive is streamed. The rules payload is bounded in memory.
use crate::{Error, Result, keys};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use ed25519_dalek::{Signature, VerifyingKey};

pub(crate) fn decode_signature(input: &[u8]) -> Result<Signature> {
    // Whitespace bytes are legal parts of a binary signature.
    if input.len() == 64 {
        return Signature::from_slice(input).map_err(|_| Error::Signature);
    }
    let trimmed = input.trim_ascii();
    if let Some(sig) = keys::unhex::<64>(trimmed) {
        return Ok(Signature::from_bytes(&sig));
    }
    if let Ok(bytes) = STANDARD
        .decode(trimmed)
        .or_else(|_| STANDARD_NO_PAD.decode(trimmed))
    {
        return Signature::from_slice(&bytes).map_err(|_| Error::Signature);
    }
    Signature::from_slice(trimmed).map_err(|_| Error::Signature)
}

pub fn verify_manifest_signature(raw: &[u8], signed: &[u8], public: &VerifyingKey) -> Result<()> {
    if raw.is_empty()
        || raw.len() as u64 > crate::MANIFEST_LIMIT
        || signed.len() > 512
        || public.is_weak()
    {
        return Err(Error::Signature);
    }
    if let Ok(sig) = decode_signature(signed)
        && public.verify_strict(raw, &sig).is_ok()
    {
        return Ok(());
    }
    // A binary signature can itself begin or end in a whitespace byte.
    // Recover exact 64-byte candidates from wrappers without stripping that byte.
    if signed.len() > 64 && signed.trim_ascii().len() < 64 {
        for (i, part) in signed.windows(64).enumerate() {
            if signed[..i].trim_ascii().is_empty()
                && signed[i + 64..].trim_ascii().is_empty()
                && let Ok(sig) = Signature::from_slice(part)
                && public.verify_strict(raw, &sig).is_ok()
            {
                return Ok(());
            }
        }
    }
    Err(Error::Signature)
}

pub(crate) fn valid_sha256(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(crate) fn verify_sha256(expected: &str, digest: [u8; 32]) -> Result<()> {
    if keys::unhex::<32>(expected.as_bytes()).ok_or(Error::Manifest)? != digest {
        return Err(Error::Hash);
    }
    Ok(())
}
