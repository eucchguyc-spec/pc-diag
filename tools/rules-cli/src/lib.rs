//! Shared by the desktop package's CLI and the Linux publishing job.
#![forbid(unsafe_code)]
mod sync;
#[cfg(test)]
mod tests;

use chrono::{Datelike, NaiveDate, Utc};
use diag_model::{KnownErrorRule, KnownErrorsDb};
use diag_updater::{
    keys::KeySource,
    rules_updater::{MAX_RULES_BYTES, parse_and_validate_rules_db, sign_rules_manifest},
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(clap::Subcommand)]
pub enum Command {
    /// Validate the entire rules file and optionally require a version increase.
    Validate {
        path: PathBuf,
        #[arg(long)]
        prev_version: Option<u64>,
    },
    /// Advance the UTC date and sequence without rewriting existing entries.
    BumpVersion { path: PathBuf },
    /// Sign only a valid known-errors manifest.
    Sign {
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long, conflicts_with = "key_env", required_unless_present = "key_env")]
        key: Option<PathBuf>,
        #[arg(long, required_unless_present = "key")]
        key_env: Option<String>,
        #[arg(long)]
        out: PathBuf,
        /// Require the signing key to match the deployed clients.
        #[arg(long)]
        require_embedded: bool,
    },
    /// Import new Microsoft bug check and kernel live dump symbols.
    SyncUpstream {
        #[arg(long)]
        rules: PathBuf,
        #[arg(long, default_value_t = 50)]
        max_new: usize,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        github_output: Option<PathBuf>,
    },
}

impl Command {
    pub fn run(self, stdout: &mut dyn Write) -> io::Result<()> {
        match self {
            Self::Validate { path, prev_version } => {
                let db = Database::open(&path)?.parsed;
                if prev_version.is_some_and(|old| db.db_version <= old) {
                    return Err(invalid("db_version must increase"));
                }
                writeln!(
                    stdout,
                    "db_version={} entry_count={}",
                    db.db_version,
                    db.entries.len()
                )
            }
            Self::BumpVersion { path } => {
                let db = Database::open(&path)?;
                let updated = db.revised(&[], today())?;
                db.commit(&updated)?;
                writeln!(stdout, "db_version={}", updated.version)
            }
            Self::Sign {
                manifest,
                key,
                key_env,
                out,
                require_embedded,
            } => {
                let source = match (&key, &key_env) {
                    (Some(file), None) => KeySource::File(file),
                    (None, Some(env)) => KeySource::Environment(env),
                    _ => return Err(invalid("select exactly one signing source")),
                };
                sign_rules_manifest(&manifest, source, &out, require_embedded)
                    .map_err(io::Error::other)?;
                writeln!(stdout, "Signed known-errors manifest")
            }
            Self::SyncUpstream {
                rules,
                max_new,
                dry_run,
                github_output,
            } => sync::run(&rules, max_new, dry_run, github_output.as_deref(), stdout),
        }
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn today() -> NaiveDate {
    chrono::DateTime::<Utc>::from(std::time::SystemTime::now()).date_naive()
}

fn next_version(old: u64, today: NaiveDate) -> io::Result<u64> {
    let day = today.year() as u64 * 10_000 + u64::from(today.month() * 100 + today.day());
    if old / 100 < day {
        Ok(day * 100 + 1)
    } else if old % 100 < 99 {
        Ok(old + 1)
    } else {
        Err(invalid("daily version sequence exhausted"))
    }
}

struct Database<'p> {
    path: &'p Path,
    raw: Vec<u8>,
    parsed: KnownErrorsDb,
}

struct Revision {
    version: u64,
    bytes: Vec<u8>,
}

fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_RULES_BYTES {
        return Err(invalid("expected a regular rules file within size limit"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_RULES_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

impl<'p> Database<'p> {
    fn open(path: &'p Path) -> io::Result<Self> {
        let raw = read_file(path)?;
        let parsed = parse_and_validate_rules_db(&raw).map_err(io::Error::other)?;
        Ok(Self { path, raw, parsed })
    }

    fn revised(&self, extra: &[KnownErrorRule], date: NaiveDate) -> io::Result<Revision> {
        // Keep the exact JSON of EVERY existing entry, even custom formatting
        // and escapes. Only the schema-1 envelope and the appended tail are new.
        #[derive(serde::Deserialize)]
        struct Original<'a> {
            #[serde(borrow)]
            entries: &'a serde_json::value::RawValue,
        }
        let original: Original<'_> = serde_json::from_slice(&self.raw)?;
        let array = original
            .entries
            .get()
            .strip_suffix(']')
            .ok_or_else(|| invalid("entries"))?;
        let version = next_version(self.parsed.db_version, date)?;
        let mut candidate = format!(
            "{{\n  \"schema_version\": 1,\n  \"db_version\": {version},\n  \"entries\": {}",
            array.trim_end()
        );
        for rule in extra {
            candidate.push_str(",\n    ");
            candidate.push_str(&serde_json::to_string_pretty(rule)?.replace('\n', "\n    "));
        }
        candidate.push_str("\n  ]\n}\n");
        let bytes = candidate.into_bytes();
        let verified = parse_and_validate_rules_db(&bytes).map_err(io::Error::other)?;
        let before = &self.parsed.entries;
        if verified.db_version != version
            || version <= self.parsed.db_version
            || verified.entries.len() != before.len() + extra.len()
            || !verified.entries.starts_with(before)
            || !verified.entries.ends_with(extra)
        {
            return Err(invalid("append-only check failed"));
        }
        Ok(Revision { version, bytes })
    }

    fn commit(&self, revision: &Revision) -> io::Result<()> {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(&revision.bytes)?;
        tmp.as_file()
            .set_permissions(fs::metadata(self.path)?.permissions())?;
        tmp.as_file().sync_all()?;
        if read_file(self.path)? != self.raw {
            return Err(invalid("rules changed while preparing the update"));
        }
        tmp.persist(self.path).map_err(|e| e.error)?;
        Ok(())
    }
}
