//! Portable rule data. A verified database is immutable once indexed, so handles
//! can outlive a short read lock even when another thread installs a newer DB.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KnownErrorsDb {
    pub schema_version: u32,
    pub db_version: u64,
    pub entries: Vec<KnownErrorRule>,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KnownErrorRule {
    pub id: String,
    pub domain: String,
    pub match_criteria: KnownErrorMatchCriteria,
    pub severity: String,
    pub title: String,
    pub spec: String,
    pub causes: Vec<String>,
    pub check: String,
    pub source: String,
    pub needs_review: bool,
    pub updated_at: String,
}

/// In a query, pass the full device identifier for prefix tests, and the
/// provider / code / observed text for keyword tests. Omitted observations
/// never satisfy an explicit rule condition.
#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KnownErrorMatchCriteria {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cm_prob_code: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_channel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bugcheck_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_dump_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vid_pid_prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyword_contains: Option<String>,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KnownErrorsManifest {
    pub kind: String,
    pub schema_version: u32,
    pub db_version: u64,
    pub min_app_version: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub download_url: String,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KnownErrorsStatus {
    pub db_version: u64,
    pub entry_count: usize,
    pub source: String,
    pub auto_update_enabled: bool,
    pub last_checked_at_utc: Option<DateTime<Utc>>,
    pub last_updated_at_utc: Option<DateTime<Utc>>,
    pub last_outcome: String,
    /// Public error code only. Never include paths, URLs or response text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

pub const BUILTIN_KNOWN_ERRORS_JSON: &str = include_str!("../../../rules/known-errors.json");

pub fn builtin_known_errors_index() -> &'static KnownErrorsIndex {
    static BUILTIN: OnceLock<KnownErrorsIndex> = OnceLock::new();
    BUILTIN.get_or_init(|| {
        KnownErrorsIndex::new(
            serde_json::from_str(BUILTIN_KNOWN_ERRORS_JSON).expect("checked-in known-errors.json"),
        )
    })
}

pub fn builtin_known_errors() -> KnownErrorsDb {
    builtin_known_errors_index().0.db.clone()
}

// A tagged numeric key keeps identically numbered events, device problems,
// stop codes and live reports independent within the same hash table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Device(u32),
    Event(u32),
    Stop(u32),
    Live(u32),
    TextOnly,
}

#[derive(Debug)]
struct IndexData {
    db: KnownErrorsDb,
    buckets: HashMap<Key, Vec<usize>>,
    ids: HashMap<String, usize>,
}

#[derive(Debug, Clone)]
pub struct KnownErrorsIndex(Arc<IndexData>);

fn debugger_code(input: &str) -> Option<u32> {
    let digits = input
        .strip_prefix("0x")
        .or_else(|| input.strip_prefix("0X"))
        .unwrap_or(input);
    if !(1..=8).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

#[derive(Default)]
struct Observation<'a> {
    device: Option<u32>,
    channel: Option<&'a str>,
    event: Option<u32>,
    stop: Option<u32>,
    live: Option<u32>,
    hardware: Option<&'a str>,
    driver: Option<&'a str>,
    text: Option<&'a str>,
}

impl<'a> From<&'a KnownErrorMatchCriteria> for Observation<'a> {
    fn from(m: &'a KnownErrorMatchCriteria) -> Self {
        Self {
            device: m.cm_prob_code,
            channel: m.event_channel.as_deref(),
            event: m.event_id,
            stop: m.bugcheck_code.as_deref().and_then(debugger_code),
            live: m.live_dump_code.as_deref().and_then(debugger_code),
            hardware: m.vid_pid_prefix.as_deref(),
            driver: m.driver_name.as_deref(),
            text: m.keyword_contains.as_deref(),
        }
    }
}

impl Observation<'_> {
    fn keys(&self) -> impl Iterator<Item = Key> {
        [
            self.device.map(Key::Device),
            self.event.map(Key::Event),
            self.stop.map(Key::Stop),
            self.live.map(Key::Live),
            Some(Key::TextOnly),
        ]
        .into_iter()
        .flatten()
    }

    fn matches(&self, m: &KnownErrorMatchCriteria) -> bool {
        let codes_equal = |rule: &Option<String>, actual: Option<u32>| {
            rule.as_deref()
                .is_none_or(|s| debugger_code(s).is_some_and(|n| actual == Some(n)))
        };
        let exact = |rule: &Option<String>, actual: Option<&str>| {
            rule.as_deref()
                .is_none_or(|s| actual.is_some_and(|v| v.eq_ignore_ascii_case(s)))
        };
        m.cm_prob_code.is_none_or(|n| self.device == Some(n))
            && m.event_id.is_none_or(|n| self.event == Some(n))
            && codes_equal(&m.bugcheck_code, self.stop)
            && codes_equal(&m.live_dump_code, self.live)
            && exact(&m.event_channel, self.channel)
            && exact(&m.driver_name, self.driver)
            && m.vid_pid_prefix.as_deref().is_none_or(|prefix| {
                self.hardware
                    .and_then(|id| id.get(..prefix.len()))
                    .is_some_and(|s| !prefix.is_empty() && s.eq_ignore_ascii_case(prefix))
            })
            && m.keyword_contains.as_deref().is_none_or(|term| {
                !term.is_empty()
                    && self.text.is_some_and(|s| {
                        s.as_bytes()
                            .windows(term.len())
                            .any(|chunk| chunk.eq_ignore_ascii_case(term.as_bytes()))
                    })
            })
    }
}

impl KnownErrorMatchCriteria {
    fn specificity(&self) -> (usize, usize) {
        let count = [
            self.cm_prob_code.is_some(),
            self.event_channel.is_some(),
            self.event_id.is_some(),
            self.bugcheck_code.is_some(),
            self.live_dump_code.is_some(),
            self.vid_pid_prefix.is_some(),
            self.driver_name.is_some(),
            self.keyword_contains.is_some(),
        ]
        .into_iter()
        .filter(|present| *present)
        .count();
        (count, self.vid_pid_prefix.as_ref().map_or(0, String::len))
    }
}

impl KnownErrorsIndex {
    pub fn new(db: KnownErrorsDb) -> Self {
        let mut buckets = HashMap::<Key, Vec<usize>>::new();
        let mut ids = HashMap::with_capacity(db.entries.len());
        for (i, entry) in db.entries.iter().enumerate() {
            let m = &entry.match_criteria;
            if m.specificity().0 == 0 {
                continue;
            }
            // An AND rule needs just one primary bucket. The remaining fields
            // are checked at lookup, without duplicating the rule or result.
            let key = Observation::from(m).keys().next().unwrap_or(Key::TextOnly);
            buckets.entry(key).or_default().push(i);
            ids.insert(entry.id.clone(), i);
        }
        Self(Arc::new(IndexData { db, buckets, ids }))
    }

    pub fn db_version(&self) -> u64 {
        self.0.db.db_version
    }
    pub fn entries(&self) -> &[KnownErrorRule] {
        &self.0.db.entries
    }
    pub fn len(&self) -> usize {
        self.entries().len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries().is_empty()
    }

    pub fn by_id(&self, id: &str) -> Option<&KnownErrorRule> {
        self.0.ids.get(id).map(|&idx| &self.entries()[idx])
    }

    fn lookup(&self, q: Observation<'_>) -> Option<&KnownErrorRule> {
        q.keys()
            .filter_map(|k| self.0.buckets.get(&k))
            .flatten()
            .filter(|&&i| q.matches(&self.entries()[i].match_criteria))
            .max_by_key(|&&i| {
                let r = &self.entries()[i];
                (
                    r.match_criteria.specificity(),
                    r.source == "curated",
                    std::cmp::Reverse(i),
                )
            })
            .map(|&i| &self.entries()[i])
    }

    pub fn find(&self, query: &KnownErrorMatchCriteria) -> Option<&KnownErrorRule> {
        self.lookup(query.into())
    }

    pub fn find_cm_problem(&self, code: u32, is_usb: bool) -> Option<&KnownErrorRule> {
        self.lookup(Observation {
            device: Some(code),
            hardware: is_usb.then_some("USB\\"),
            ..Default::default()
        })
    }

    pub fn bugcheck(&self, code: u32) -> Option<&KnownErrorRule> {
        self.lookup(Observation {
            stop: Some(code),
            ..Default::default()
        })
    }

    pub fn live_dump(&self, code: u32) -> Option<&KnownErrorRule> {
        self.lookup(Observation {
            live: Some(code),
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests;
