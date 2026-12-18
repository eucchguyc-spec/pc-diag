//! Authenticated data-only updates. This channel never extracts, runs or
//! replaces executables, even when it shares the app's release public key.
mod cache;
mod validation;

pub use validation::{parse_and_validate_rules_db, parse_rule_code, validate_rules_manifest};

use crate::{Error, Result, download, keys, verify};
use diag_model::{KnownErrorsDb, KnownErrorsManifest, UpdateConfig};
use ed25519_dalek::VerifyingKey;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub const MAX_RULES_BYTES: u64 = 8 * 1024 * 1024;
const SIGNATURE_LIMIT: u64 = 512;
const DEADLINE: Duration = Duration::from_secs(6);
pub const BUGCHECK_URL: &str = "https://raw.githubusercontent.com/MicrosoftDocs/windows-driver-docs/staging/windows-driver-docs-pr/debugger/bug-check-code-reference2.md";
pub const LIVE_DUMP_URL: &str = "https://raw.githubusercontent.com/MicrosoftDocs/windows-driver-docs/staging/windows-driver-docs-pr/debugger/kernel-live-dump-code-reference.md";

#[derive(Debug)]
pub enum RulesUpdateOutcome {
    NotModified,
    UpToDate,
    Updated {
        manifest: KnownErrorsManifest,
        db: KnownErrorsDb,
        etag: Option<String>,
        persisted_to_disk: bool,
    },
    SkippedIncompatible {
        reason: String,
    },
}

pub fn sign_rules_manifest(
    path: &Path,
    source: keys::KeySource<'_>,
    output: &Path,
    require_embedded: bool,
) -> Result<()> {
    keys::sign_checked(path, source, output, require_embedded, |bytes| {
        validate_rules_manifest(bytes).map(drop)
    })
}

fn valid_etag(tag: &str) -> bool {
    if tag.len() > 512 {
        return false;
    }
    tag.strip_prefix("W/")
        .unwrap_or(tag)
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .is_some_and(|s| s.bytes().all(|b| b == 0x21 || (0x23..=0x7e).contains(&b)))
}

fn active(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

struct Reply {
    bytes: Vec<u8>,
    etag: Option<String>,
}

trait Fetch {
    fn get(&mut self, url: &str, etag: Option<&str>, limit: u64) -> Result<Option<Reply>>;
    fn bytes(&mut self, url: &str, limit: u64) -> Result<Vec<u8>> {
        self.get(url, None, limit)?
            .map(|r| r.bytes)
            .ok_or(Error::Http(304))
    }
}

struct Https<'a> {
    agent: ureq::Agent,
    deadline: Instant,
    cancel: &'a AtomicBool,
}

impl<'a> Https<'a> {
    fn new(cancel: &'a AtomicBool) -> Self {
        Self {
            agent: download::client(),
            deadline: Instant::now() + DEADLINE,
            cancel,
        }
    }
}

impl Fetch for Https<'_> {
    fn get(&mut self, url: &str, etag: Option<&str>, limit: u64) -> Result<Option<Reply>> {
        active(self.cancel)?;
        let budget = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(Error::Network)?;
        let mut request = self
            .agent
            .get(url)
            .header("User-Agent", concat!("pc-diag/", env!("CARGO_PKG_VERSION")));
        if let Some(tag) = etag {
            request = request.header("If-None-Match", tag);
        }
        // The shared client disables redirects. There is no GitHub release CDN
        // exception for Pages or the two fixed raw Markdown sources.
        let mut resp = request
            .config()
            .timeout_global(Some(budget))
            .build()
            .call()
            .map_err(|_| Error::Network)?;
        active(self.cancel)?;
        match resp.status().as_u16() {
            200 => {}
            304 if etag.is_some() => return Ok(None),
            n => return Err(Error::Http(n)),
        }
        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .filter(|s| valid_etag(s))
            .map(str::to_owned);
        let mut reader = resp.body_mut().as_reader().take(limit + 1);
        let mut block = [0; 16384];
        let mut bytes = Vec::new();
        loop {
            active(self.cancel)?;
            let n = reader.read(&mut block).map_err(|_| Error::Network)?;
            if n == 0 {
                break;
            }
            if (bytes.len() + n) as u64 > limit {
                return Err(Error::Size);
            }
            bytes.extend_from_slice(&block[..n]);
        }
        Ok(Some(Reply { bytes, etag }))
    }
}

pub fn fetch_upstream_markdown(url: &str) -> Result<String> {
    if !matches!(url, BUGCHECK_URL | LIVE_DUMP_URL) {
        return Err(Error::Url);
    }
    let bytes = Https::new(&AtomicBool::new(false)).bytes(url, 2 * 1024 * 1024)?;
    String::from_utf8(bytes).map_err(|_| Error::Rules("invalid upstream UTF-8"))
}

struct Signed {
    manifest: KnownErrorsManifest,
    raw: Vec<u8>,
    signature: Vec<u8>,
    etag: Option<String>,
}

impl Signed {
    fn authenticate(
        reply: Reply,
        signature: Vec<u8>,
        key: &VerifyingKey,
        current: u64,
    ) -> Result<Self> {
        verify::verify_manifest_signature(&reply.bytes, &signature, key)?;
        let manifest = validate_rules_manifest(&reply.bytes)?;
        if manifest.db_version < current {
            return Err(Error::Version);
        }
        Ok(Self {
            manifest,
            raw: reply.bytes,
            signature,
            etag: reply.etag,
        })
    }
    fn verify_db(&self, bytes: &[u8]) -> Result<KnownErrorsDb> {
        if bytes.len() as u64 != self.manifest.size_bytes {
            return Err(Error::Size);
        }
        verify::verify_sha256(&self.manifest.sha256, Sha256::digest(bytes).into())?;
        let db = parse_and_validate_rules_db(bytes)?;
        if db.db_version != self.manifest.db_version
            || db.schema_version != self.manifest.schema_version
        {
            return Err(Error::Version);
        }
        Ok(db)
    }
}

fn offer(
    fetch: &mut impl Fetch,
    config: &UpdateConfig,
    current: u64,
    etag: Option<&str>,
    key: &VerifyingKey,
) -> Result<Option<Signed>> {
    if !config.rules_enabled {
        return Err(Error::Disabled);
    }
    let url = validation::endpoint(config)?;
    let validator = etag.filter(|s| valid_etag(s));
    let Some(reply) = fetch.get(url, validator, crate::MANIFEST_LIMIT)? else {
        return if validator.is_some() {
            Ok(None)
        } else {
            Err(Error::Http(304))
        };
    };
    let signature = fetch.bytes(&format!("{url}.sig"), SIGNATURE_LIMIT)?;
    Signed::authenticate(reply, signature, key, current).map(Some)
}

/// Check only. Do not persist the server ETag before installing the payload.
pub fn check_rules_manifest(config: &UpdateConfig, current: u64) -> Result<KnownErrorsManifest> {
    let cancel = AtomicBool::new(false);
    let mut client = Https::new(&cancel);
    let key = keys::public_key()?;
    let get = |client: &mut Https<'_>| offer(client, config, current, None, &key);
    let signed = match get(&mut client) {
        Err(Error::Http(404)) => get(&mut client)?,
        other => other?,
    };
    signed.map(|s| s.manifest).ok_or(Error::Http(304))
}

pub fn load_cached_rules_db(
    config: &UpdateConfig,
    root: &Path,
    current: u64,
) -> Option<(KnownErrorsDb, Option<String>)> {
    validation::endpoint(config).ok()?;
    cache::load(root, current, &keys::public_key().ok()?).ok()
}

pub fn check_and_fetch_rules_db(
    config: &UpdateConfig,
    root: &Path,
    current: u64,
    etag: Option<&str>,
    cancel: &AtomicBool,
) -> Result<RulesUpdateOutcome> {
    let mut validator = etag.filter(|s| valid_etag(s)).map(str::to_owned);
    poll_rules_db(config, root, current, &mut validator, cancel)
}

/// Retain a verified validator even when the built-in version is already
/// current. Never advance it on a failed or incompatible response.
pub fn poll_rules_db(
    config: &UpdateConfig,
    root: &Path,
    current: u64,
    etag: &mut Option<String>,
    cancel: &AtomicBool,
) -> Result<RulesUpdateOutcome> {
    update(
        &mut Https::new(cancel),
        config,
        root,
        current,
        etag,
        cancel,
        &keys::public_key()?,
    )
}

fn update(
    fetch: &mut impl Fetch,
    config: &UpdateConfig,
    root: &Path,
    current: u64,
    etag: &mut Option<String>,
    cancel: &AtomicBool,
    key: &VerifyingKey,
) -> Result<RulesUpdateOutcome> {
    use RulesUpdateOutcome::*;
    let initial = etag.clone();
    let mut attempt = |validator: Option<&str>| {
        active(cancel)?;
        let signed = match offer(fetch, config, current, validator, key) {
            Ok(None) => return Ok(NotModified),
            Err(Error::Minimum) => {
                return Ok(SkippedIncompatible {
                    reason: "Unsupported schema or minimum app version".into(),
                });
            }
            Ok(Some(signed)) => signed,
            Err(e) => return Err(e),
        };
        if signed.manifest.db_version == current {
            *etag = signed.etag;
            return Ok(UpToDate);
        }
        active(cancel)?;
        let data = fetch.bytes(&signed.manifest.download_url, signed.manifest.size_bytes)?;
        let db = signed.verify_db(&data)?;
        active(cancel)?;
        let persisted_to_disk = match cache::save(root, &signed, &data, key) {
            Ok(()) => true,
            Err(Error::Io(_)) => false,
            Err(e) => return Err(e),
        };
        *etag = signed.etag.clone();
        Ok(Updated {
            manifest: signed.manifest,
            db,
            etag: signed.etag,
            persisted_to_disk,
        })
    };
    // A deployment can remove the object after we have verified a previous
    // manifest. Refresh all three responses once under the same time budget.
    match attempt(initial.as_deref()) {
        Err(Error::Http(404)) => attempt(None),
        other => other,
    }
}

#[cfg(test)]
mod tests;
