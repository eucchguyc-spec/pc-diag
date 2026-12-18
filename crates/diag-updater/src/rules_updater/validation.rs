//! Signed wire data is stricter than model defaults used by old snapshots.
use super::MAX_RULES_BYTES;
use crate::{Error, Result, verify};
use chrono::NaiveDate;
use diag_model::{
    KnownErrorMatchCriteria, KnownErrorRule, KnownErrorsDb, KnownErrorsManifest, UpdateConfig,
};
use semver::Version;
use serde_json::Value;
use std::collections::HashSet;

pub fn parse_rule_code(s: &str) -> Option<u32> {
    let hex = s.strip_prefix("0x")?;
    if !(1..=8).contains(&hex.len()) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn valid_version(version: u64) -> bool {
    let text = version.to_string();
    text.len() == 10
        && !version.is_multiple_of(100)
        && NaiveDate::parse_from_str(&text[..8], "%Y%m%d").is_ok()
}

fn text(s: &str, limit: usize) -> bool {
    s.len() <= limit
        && !s.trim().is_empty()
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
}

fn criteria(c: &KnownErrorMatchCriteria) -> Result<()> {
    if c.cm_prob_code.is_none()
        && c.event_id.is_none()
        && c.bugcheck_code.is_none()
        && c.live_dump_code.is_none()
        && c.event_channel.is_none()
        && c.vid_pid_prefix.is_none()
        && c.driver_name.is_none()
        && c.keyword_contains.is_none()
    {
        return Err(Error::Rules("empty match criteria"));
    }
    if c.cm_prob_code.is_some_and(|code| code > 65535)
        || c.event_id.is_some_and(|code| code > 65535)
        || [c.bugcheck_code.as_deref(), c.live_dump_code.as_deref()]
            .into_iter()
            .flatten()
            .any(|code| parse_rule_code(code).is_none())
    {
        return Err(Error::Rules("invalid code"));
    }
    if [
        c.event_channel.as_deref(),
        c.vid_pid_prefix.as_deref(),
        c.driver_name.as_deref(),
        c.keyword_contains.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|s| !text(s, 512))
    {
        return Err(Error::Rules("invalid match string"));
    }
    Ok(())
}

fn rule(entry: &KnownErrorRule) -> Result<()> {
    if !(1..=128).contains(&entry.id.len())
        || !entry
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(Error::Rules("invalid id"));
    }
    if !matches!(
        entry.domain.as_str(),
        "device" | "event" | "storage" | "gpu" | "ram" | "cpu" | "platform"
    ) || !matches!(entry.severity.as_str(), "info" | "warning" | "critical")
        || !matches!(entry.source.as_str(), "curated" | "upstream-auto")
        || entry.source == "upstream-auto" && (!entry.needs_review || entry.severity != "info")
    {
        return Err(Error::Rules("invalid domain, severity or source"));
    }
    if !text(&entry.title, 256)
        || !text(&entry.spec, 4096)
        || !text(&entry.check, 4096)
        || entry.causes.len() > 32
        || entry.causes.iter().any(|s| !text(s, 1024))
    {
        return Err(Error::Rules("invalid text"));
    }
    if entry.updated_at.len() != 10
        || NaiveDate::parse_from_str(&entry.updated_at, "%Y-%m-%d").is_err()
    {
        return Err(Error::Rules("invalid updated_at"));
    }
    criteria(&entry.match_criteria)
}

pub fn parse_and_validate_rules_db(bytes: &[u8]) -> Result<KnownErrorsDb> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_RULES_BYTES {
        return Err(Error::Size);
    }
    // Check the shape before allocating full rule structs. In particular, serde
    // accepts struct-as-array and defaults absent causes / needs_review.
    {
        let wire: Value =
            serde_json::from_slice(bytes).map_err(|_| Error::Rules("malformed JSON"))?;
        let entries = wire
            .get("entries")
            .and_then(Value::as_array)
            .ok_or(Error::Rules("missing entries"))?;
        if !(1..=20_000).contains(&entries.len()) {
            return Err(Error::Rules("invalid entry count"));
        }
        for entry in entries {
            if !entry.get("needs_review").is_some_and(Value::is_boolean)
                || !entry
                    .get("causes")
                    .is_some_and(|v| v.as_array().is_some_and(|a| a.len() <= 32))
                || !entry.get("match_criteria").is_some_and(Value::is_object)
            {
                return Err(Error::Rules("missing or invalid rule fields"));
            }
        }
    }
    // Parse the original bytes, not the Value. Duplicate object keys, unknown
    // fields (including command-like fields), and wrong types must fail closed.
    let db: KnownErrorsDb =
        serde_json::from_slice(bytes).map_err(|_| Error::Rules("invalid or duplicate field"))?;
    if db.schema_version != 1 || !valid_version(db.db_version) {
        return Err(Error::Rules("invalid schema or db_version"));
    }
    let mut ids = HashSet::with_capacity(db.entries.len());
    for entry in &db.entries {
        rule(entry)?;
        if !ids.insert(entry.id.as_str()) {
            return Err(Error::Rules("duplicate id"));
        }
    }
    Ok(db)
}

// Only the compiled project endpoint is trusted. A different origin in a
// copied config.toml cannot redirect an elevated client or its validator.
pub(super) fn endpoint(config: &UpdateConfig) -> Result<&str> {
    if config.rules_manifest_url != UpdateConfig::default().rules_manifest_url {
        return Err(Error::Url);
    }
    Ok(&config.rules_manifest_url)
}

pub fn validate_rules_manifest(bytes: &[u8]) -> Result<KnownErrorsManifest> {
    if bytes.len() as u64 > crate::MANIFEST_LIMIT || !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(Error::Manifest);
    }
    let m: KnownErrorsManifest = serde_json::from_slice(bytes).map_err(|_| Error::Manifest)?;
    if m.kind != "known-errors-db"
        || m.schema_version == 0
        || !valid_version(m.db_version)
        || !verify::valid_sha256(&m.sha256)
        || !(1..=MAX_RULES_BYTES).contains(&m.size_bytes)
        || m.min_app_version.len() > 128
    {
        return Err(Error::Manifest);
    }
    let project = UpdateConfig::default();
    let prefix = endpoint(&project)?
        .strip_suffix("known-errors-manifest.json")
        .ok_or(Error::Url)?;
    if m.download_url != format!("{prefix}known-errors-{}.json", m.db_version) {
        return Err(Error::Url);
    }
    let minimum = Version::parse(&m.min_app_version).map_err(|_| Error::Manifest)?;
    if m.schema_version != 1
        || minimum
            .cmp_precedence(&Version::parse(crate::VERSION).map_err(|_| Error::Version)?)
            .is_gt()
    {
        return Err(Error::Minimum);
    }
    Ok(m)
}
