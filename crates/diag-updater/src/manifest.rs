//! Release identities and the signature boundary. Never parse or reserialize
//! untrusted JSON before verifying the bytes that actually arrived.
use crate::{Error, Result, keys};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use diag_model::{UpdateConfig, UpdateManifest};
use ed25519_dalek::{Signature, VerifyingKey};
use semver::Version;

fn decode_signature(input: &[u8]) -> Result<Signature> {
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

pub fn releases_url(cfg: &UpdateConfig) -> Result<String> {
    let owner = &cfg.repo_owner;
    let repo = &cfg.repo_name;
    if owner.is_empty()
        || owner.len() > 39
        || owner.starts_with('-')
        || owner.ends_with('-')
        || owner.contains("--")
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || repo.is_empty()
        || repo.len() > 100
        || matches!(repo.as_str(), "." | "..")
        || !repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
    {
        return Err(Error::NoRepository);
    }
    Ok(format!("https://github.com/{owner}/{repo}/releases"))
}

pub fn validate_download_url(url: &str, cfg: &UpdateConfig) -> Result<()> {
    let prefix = format!("{}/download/", releases_url(cfg)?);
    let (tag, asset) = url
        .strip_prefix(&prefix)
        .and_then(|s| s.split_once('/'))
        .ok_or(Error::Url)?;
    for part in [tag, asset] {
        if part.is_empty()
            || part.len() > 180
            || part.contains("..")
            || part == "."
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+'))
        {
            return Err(Error::Url);
        }
    }
    Ok(())
}

fn version(s: &str) -> Result<Version> {
    Version::parse(s).map_err(|_| Error::Version)
}
pub fn should_offer_update(current: &str, candidate: &str) -> bool {
    match (Version::parse(current), Version::parse(candidate)) {
        (Ok(installed), Ok(incoming)) => incoming.cmp_precedence(&installed).is_gt(),
        _ => false,
    }
}

pub(crate) struct Verified(pub(crate) UpdateManifest);
pub(crate) fn authenticate(
    raw: &[u8],
    signature: &[u8],
    key: &VerifyingKey,
    cfg: &UpdateConfig,
) -> Result<Verified> {
    verify_manifest_signature(raw, signature, key)?;
    use serde::Deserialize;
    let mut json = serde_json::Deserializer::from_slice(raw);
    let m = UpdateManifest::deserialize(&mut json).map_err(|_| Error::Manifest)?;
    json.end().map_err(|_| Error::Manifest)?;
    let parsed = version(&m.version)?;
    if m.schema_version != 1
        || m.channel != "stable"
        || !parsed.pre.is_empty()
        || m.published_at_utc.timestamp() <= 0
        || !(1..=crate::MAX_ASSET).contains(&m.size_bytes)
        || m.sha256.len() != 64
        || !m
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        || m.asset_name != format!("pc-diag-v{}-windows-x64.zip", m.version)
    {
        return Err(Error::Manifest);
    }
    validate_download_url(&m.download_url, cfg)?;
    if m.download_url
        != format!(
            "{}/download/v{}/{}",
            releases_url(cfg)?,
            m.version,
            m.asset_name
        )
    {
        return Err(Error::Url);
    }
    if let Some(min) = &m.min_supported_from
        && version(min)?
            .cmp_precedence(&version(crate::VERSION)?)
            .is_gt()
    {
        return Err(Error::Minimum);
    }
    Ok(Verified(m))
}

pub(crate) fn offer(current: &str, next: &str, allow_downgrade: bool) -> Result<bool> {
    let ord = version(next)?.cmp_precedence(&version(current)?);
    Ok(ord.is_gt() || (allow_downgrade && ord.is_lt()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    fn ephemeral() -> SigningKey {
        let mut seed = zeroize::Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut seed[..]).unwrap();
        SigningKey::from_bytes(&seed)
    }
    #[test]
    fn signatures_are_over_original_bytes_and_support_all_wire_encodings() {
        let key = ephemeral();
        let bytes = br#"{"schema_version":1, "version":"0.7.1"}"#;
        let sig = key.sign(bytes).to_bytes();
        let hex = sig.iter().map(|b| format!("{b:02x}")).collect::<String>();
        for data in [
            sig.to_vec(),
            format!("  {hex}\r\n").into_bytes(),
            format!("{}\n", STANDARD.encode(sig)).into_bytes(),
        ] {
            verify_manifest_signature(bytes, &data, &key.verifying_key()).unwrap();
            assert!(verify_manifest_signature(bytes, &data, &ephemeral().verifying_key()).is_err());
            for i in 0..bytes.len() {
                let mut corrupted = *bytes;
                corrupted[i] ^= 1;
                assert!(
                    verify_manifest_signature(&corrupted, &data, &key.verifying_key()).is_err()
                );
            }
        }
        let mut raw = sig;
        raw[0] = b' ';
        raw[63] = b'\n';
        assert_eq!(decode_signature(&raw).unwrap().to_bytes(), raw);
    }
    #[test]
    fn designated_repository_is_used_without_a_per_machine_config() {
        let cfg = UpdateConfig::default();
        let owner = option_env!("PC_DIAG_REPO_OWNER").unwrap_or("eucchguyc-spec");
        let repo = option_env!("PC_DIAG_REPO_NAME").unwrap_or("pc-diag");
        let base = format!("https://github.com/{owner}/{repo}/releases");
        assert_eq!(releases_url(&cfg).unwrap(), base);
        let asset = format!("{base}/download/v0.7.1/pc-diag-v0.7.1-windows-x64.zip");
        validate_download_url(&asset, &cfg).unwrap();
        assert!(
            validate_download_url(&asset.replace(&base, &format!("{base}-extra")), &cfg).is_err()
        );
    }

    #[test]
    fn exact_owner_https_release_and_semver_only() {
        let cfg = UpdateConfig {
            repo_owner: "unit".into(),
            repo_name: "app".into(),
            ..Default::default()
        };
        let good = "https://github.com/unit/app/releases/download/v0.7.1/app.zip";
        assert!(validate_download_url(good, &cfg).is_ok());
        for bad in [
            "http://github.com",
            "https://github.com.evil.example",
            "https://github.com@evil.example",
            "https://evil.example",
        ] {
            assert!(validate_download_url(&good.replace("https://github.com", bad), &cfg).is_err());
        }
        for path in [
            "../file.zip",
            "%2e%2e/file.zip",
            "v7/f.zip?x",
            "v7/f.zip#frag",
            r"v7/file\test.zip",
            "v7/file/x",
        ] {
            assert!(validate_download_url(&good.replace("v0.7.1/app.zip", path), &cfg).is_err());
        }
        assert!(!should_offer_update("0.6.0", "0.5.0"));
        assert!(!should_offer_update("0.6.0", "0.6.0"));
        assert!(!should_offer_update("0.6.0", "0.6.0+new"));
        assert!(should_offer_update("0.6.0", "0.10.0"));
        assert!(offer("0.6.0", "0.5.0", true).unwrap());
        assert!(!offer("0.6.0", "0.6.0", true).unwrap());
    }
}
