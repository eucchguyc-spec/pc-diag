//! Signing is a CLI/CI operation. No private material is embedded in releases.
use crate::{Error, Result};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub const EMBEDDED_UPDATE_PUBKEY_HEX: &str =
    "2f2ec2e2bd952e4a8bf66534a0662a8b9dc7e8d30d2e65ef889439ec9e368bad";

pub(crate) fn unhex<const N: usize>(input: &[u8]) -> Option<[u8; N]> {
    let mut out = [0; N];
    decode_hex(input, &mut out).then_some(out)
}

fn decode_hex(input: &[u8], out: &mut [u8]) -> bool {
    if input.len() != out.len() * 2 {
        return false;
    }
    for (v, c) in out.iter_mut().zip(input.as_chunks::<2>().0) {
        let Some(hi) = (c[0] as char).to_digit(16) else {
            return false;
        };
        let Some(lo) = (c[1] as char).to_digit(16) else {
            return false;
        };
        *v = (hi * 16 + lo) as u8;
    }
    true
}

pub(crate) fn public_key() -> Result<VerifyingKey> {
    let raw = unhex::<32>(EMBEDDED_UPDATE_PUBKEY_HEX.trim().as_bytes()).ok_or(Error::NoKey)?;
    VerifyingKey::from_bytes(&raw)
        .ok()
        .filter(|k| !k.is_weak())
        .ok_or(Error::NoKey)
}

fn hex(input: &[u8]) -> String {
    const ALPHABET: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input {
        out.push(ALPHABET[usize::from(b >> 4)] as char);
        out.push(ALPHABET[usize::from(b & 15)] as char);
    }
    out
}

fn destination(path: &Path, private: bool) -> Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(Error::KeyPath)?;
    if name.contains(':') || name.ends_with(['.', ' ']) {
        return Err(Error::KeyPath);
    }
    if private {
        for dir in parent.ancestors() {
            if dir.join(".git").try_exists()? || dir.join("Cargo.toml").try_exists()? {
                return Err(Error::KeyPath);
            }
        }
    }
    Ok(parent.join(name))
}

fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    if let Err(err) = file.write_all(data).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(err.into());
    }
    Ok(())
}

/// Create both files exclusively. The private path must be outside source trees.
/// Write the public file first so a failed private create never rotates a key.
pub fn generate_keypair(private: &Path, public: &Path) -> Result<()> {
    let priv_path = destination(private, true)?;
    let pub_path = destination(public, false)?;
    if priv_path == pub_path || priv_path.try_exists()? || pub_path.try_exists()? {
        return Err(Error::KeyPath);
    }
    let mut seed = Zeroizing::new([0; 32]);
    getrandom::fill(&mut seed[..]).map_err(|_| Error::Entropy)?;
    let key = SigningKey::from_bytes(&seed);
    let encoded = Zeroizing::new(hex(seed.as_slice()));
    write_new(&pub_path, hex(key.verifying_key().as_bytes()).as_bytes())?;
    if let Err(e) = write_new(&priv_path, encoded.as_bytes()) {
        let _ = fs::remove_file(&pub_path);
        return Err(e);
    }
    Ok(())
}

pub enum KeySource<'a> {
    File(&'a Path),
    Environment(&'a str),
}

fn read_signing_key(source: KeySource<'_>) -> Result<SigningKey> {
    let encoded = match source {
        KeySource::File(path) => {
            let file = File::open(path).map_err(|_| Error::InvalidKey)?;
            let mut text = Zeroizing::new(String::with_capacity(257));
            file.take(257)
                .read_to_string(&mut text)
                .map_err(|_| Error::InvalidKey)?;
            text
        }
        KeySource::Environment(name) => {
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return Err(Error::InvalidKey);
            }
            Zeroizing::new(std::env::var(name).map_err(|_| Error::InvalidKey)?)
        }
    };
    signing_key(&encoded)
}

fn signing_key(text: &str) -> Result<SigningKey> {
    let mut secret = Zeroizing::new([0; 32]);
    if text.len() > 256 || !decode_hex(text.trim().as_bytes(), &mut secret[..]) {
        return Err(Error::InvalidKey);
    }
    Ok(SigningKey::from_bytes(&secret))
}

/// A CI job additionally requires the embedded public key to match, avoiding
/// publication of an update clients cannot verify.
pub fn sign_manifest(
    path: &Path,
    source: KeySource<'_>,
    output: &Path,
    require_embedded: bool,
) -> Result<()> {
    sign_checked(path, source, output, require_embedded, |_| Ok(()))
}

/// Validate the exact bytes to be signed before reading the secret.
pub(crate) fn sign_checked(
    path: &Path,
    source: KeySource<'_>,
    output: &Path,
    require_embedded: bool,
    validate: impl FnOnce(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut data = Vec::new();
    File::open(path)?
        .take(crate::MANIFEST_LIMIT + 1)
        .read_to_end(&mut data)?;
    if data.is_empty() || data.len() as u64 > crate::MANIFEST_LIMIT {
        return Err(Error::Manifest);
    }
    validate(&data)?;
    let key = read_signing_key(source)?;
    if require_embedded && key.verifying_key() != public_key()? {
        return Err(Error::InvalidKey);
    }
    let signature = key.sign(&data);
    key.verifying_key()
        .verify_strict(&data, &signature)
        .map_err(|_| Error::Signature)?;
    write_new(
        &destination(output, false)?,
        hex(&signature.to_bytes()).as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_key_destination_rejects_source_and_secret_text_is_never_echoed() {
        assert!(matches!(
            destination(Path::new("forbidden.key"), true),
            Err(Error::KeyPath)
        ));
        assert!(matches!(signing_key("invalid"), Err(Error::InvalidKey)));
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(seed.as_mut()).unwrap();
        let mut encoded = Zeroizing::new(hex(seed.as_slice()));
        encoded.push_str("\r\n");
        let decoded = signing_key(&encoded).unwrap();
        assert_eq!(
            decoded.verifying_key(),
            SigningKey::from_bytes(&seed).verifying_key()
        );
    }
}
