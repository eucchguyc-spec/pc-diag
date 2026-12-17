//! Anchor-first grouping. Each input is consumed once and only anchor times
//! participate in the lookup, so a chain of nearby records cannot widen a window.

use std::cmp::{Ordering, Reverse};
use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use diag_model::{
    DiagnosticTag, EventsReport, Incident, IncidentCategory, MinidumpSummary, RawEventRecord,
    Severity, WerReportSummary,
};

use crate::{Evidence, artifacts::bugcheck_name};

type Time = DateTime<Utc>;

// Declaration order is also the precedence for overlapping anchor windows.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Power,
    BugCheck,
    Live,
    Whea18,
    Driver,
    Whea,
    Storage,
    Context,
    Normal,
}

fn event_kind(e: &RawEventRecord) -> Kind {
    let is = |name| e.provider.eq_ignore_ascii_case(name);
    match e.event_id {
        41 if is("Microsoft-Windows-Kernel-Power") => Kind::Power,
        1001 if is("BugCheck") || is("Microsoft-Windows-WER-SystemErrorReporting") => {
            Kind::BugCheck
        }
        18 if is("Microsoft-Windows-WHEA-Logger") => Kind::Whea18,
        17 | 19 if is("Microsoft-Windows-WHEA-Logger") => Kind::Whea,
        4101 if is("Display") => Kind::Driver,
        0 | 13 | 14 | 153 if is("nvlddmkm") => Kind::Driver,
        _ if is("amdwddmg") && matches!(e.level, 2 | 3) => Kind::Driver,
        129 if is("stornvme") => Kind::Storage,
        7 | 11 | 51 | 153 if is("disk") => Kind::Storage,
        55 | 137 if is("Ntfs") || is("Microsoft-Windows-Ntfs") => Kind::Storage,
        1074 if is("User32") => Kind::Normal,
        _ => Kind::Context,
    }
}

enum Record {
    Event(RawEventRecord),
    Mini(MinidumpSummary),
    Live(MinidumpSummary),
    Wer(WerReportSummary),
}

// Compare parsed data only. Switching --include-raw-xml must not affect grouping.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Source<'a> {
    Native(&'a str, u32, &'a str, u64),
    Event(&'a str, u32, u8, &'a BTreeMap<String, String>),
    Mini(&'a str),
    Live(&'a str),
    Wer(&'a str),
}

// Legacy field strings are used for grouping only. They never supply jump
// coordinates. Native IDs are scoped to their channel, not to the provider.
fn record_key(event: &RawEventRecord) -> Option<(&str, u64)> {
    let channel = event.channel.as_deref().unwrap_or("System");
    let id = event
        .event_record_id
        .or_else(|| event.fields.get("EventRecordID")?.parse().ok())?;
    Some((channel, id))
}

// Legacy records can lack EventRecordID. A position in the sorted scan changes
// when another device reports an error at the same instant. Use FNV-1a (RFC
// 9923 §5) over the level and sorted fields instead. 0xff cannot occur in UTF-8.
fn event_fingerprint(event: &RawEventRecord) -> u64 {
    let fields = event
        .fields
        .iter()
        .flat_map(|(key, value)| key.bytes().chain([0xff]).chain(value.bytes()).chain([0xff]));
    std::iter::once(event.level)
        .chain(fields)
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

fn hex(s: &str) -> Option<u32> {
    let s = s.trim();
    u32::from_str_radix(
        s.strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s),
        16,
    )
    .ok()
}

fn number(s: &str) -> Option<u64> {
    let s = s.trim();
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(digits) => u64::from_str_radix(digits, 16).ok(),
        None => s.parse().ok(),
    }
}

impl Record {
    fn time(&self) -> Time {
        match self {
            Self::Event(e) => e.timestamp_utc,
            Self::Mini(d) | Self::Live(d) => d.timestamp_utc,
            Self::Wer(w) => w.timestamp_utc,
        }
    }

    fn source(&self) -> Source<'_> {
        match self {
            Self::Event(e) => match record_key(e) {
                Some((channel, id)) => Source::Native(&e.provider, e.event_id, channel, id),
                None => Source::Event(&e.provider, e.event_id, e.level, &e.fields),
            },
            Self::Mini(d) => Source::Mini(&d.file_path),
            Self::Live(d) => Source::Live(&d.file_path),
            Self::Wer(w) => Source::Wer(&w.archive_name),
        }
    }

    // Prefer the fuller decoding of a duplicate record, then a copy carrying
    // the original XML. Neither can change the identity of a native event.
    fn compare_copies(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Event(a), Self::Event(b)) => b
                .fields
                .len()
                .cmp(&a.fields.len())
                .then_with(|| a.fields.cmp(&b.fields))
                .then_with(|| a.level.cmp(&b.level))
                .then_with(|| b.raw_xml.cmp(&a.raw_xml)),
            _ => Ordering::Equal,
        }
    }

    fn live_code(&self) -> Option<u32> {
        match self {
            Self::Live(d) => d.bugcheck_code,
            Self::Wer(w) if w.event_type.eq_ignore_ascii_case("LiveKernelEvent") => {
                w.code.as_deref().and_then(hex)
            }
            _ => None,
        }
    }

    fn kind(&self) -> Kind {
        match self {
            Self::Event(e) => event_kind(e),
            _ if matches!(self.live_code(), Some(0x141 | 0x117 | 0x193)) => Kind::Live,
            _ => Kind::Context,
        }
    }

    fn field(&self, key: &str) -> Option<&str> {
        match self {
            Self::Event(e) => e
                .fields
                .get(key)
                .map(String::as_str)
                .filter(|s| !s.is_empty()),
            _ => None,
        }
    }

    fn device(&self) -> Option<String> {
        match self {
            Self::Event(e) => match self.kind() {
                Kind::Whea | Kind::Whea18 => {
                    if let (Some(ven), Some(dev)) = (self.field("VendorId"), self.field("DeviceId"))
                    {
                        Some(format!("VEN_{ven}&DEV_{dev}"))
                    } else {
                        self.field("ApicId").map(|id| format!("ApicId={id}"))
                    }
                }
                Kind::Driver => Some(
                    self.field("DeviceName")
                        .or_else(|| self.field("DriverName"))
                        .unwrap_or(&e.provider)
                        .to_owned(),
                ),
                _ => self.field("DeviceName").map(str::to_owned),
            },
            Self::Live(d) | Self::Mini(d) => Some(d.file_name.clone()),
            Self::Wer(w) => Some(w.archive_name.clone()),
        }
    }

    fn id(&self) -> String {
        let at = self.time().to_rfc3339();
        match self {
            Self::Event(e) => match record_key(e) {
                // Preserve established System incident IDs across upgrades.
                Some(("System", id)) => format!("{at}/{}/{}/{id}", e.provider, e.event_id),
                Some((channel, id)) => format!("{at}/{channel}/{}/{}/{id}", e.provider, e.event_id),
                None => format!(
                    "{at}/{}/{}/f{:016x}",
                    e.provider,
                    e.event_id,
                    event_fingerprint(e)
                ),
            },
            _ => format!("{at}/LKE"),
        }
    }
}

/// Find the nearest anchor whose inclusive [-60s, +10s] window contains t.
/// The closest earlier and later entries suffice even on very busy systems.
fn nearest(times: &BTreeMap<Time, usize>, t: Time) -> Option<usize> {
    let before = times
        .range(..=t)
        .next_back()
        .filter(|&(&at, _)| t - at <= TimeDelta::seconds(10));
    let after = times
        .range(t..)
        .next()
        .filter(|&(&at, _)| at - t <= TimeDelta::seconds(60));
    before
        .into_iter()
        .chain(after)
        .min_by_key(|&(&at, _)| (at - t).abs())
        .map(|(_, &index)| index)
}

struct Group {
    anchor: Record,
    related: Vec<Record>,
}

/// Correlate one scan, consuming each distinct record at most once. Power
/// transitions stay distinct, with nearer anchors winning within each class.
/// Non-anchor faults without an eligible anchor remain separate incidents.
pub fn correlate(data: Evidence) -> EventsReport {
    let mut report = EventsReport::default();
    report.summary.permission_warnings = data.permission_warnings;
    report.summary.permission_warnings.sort();
    report.summary.permission_warnings.dedup();
    report.collection_errors = data.collection_errors;
    report.collection_errors.sort();
    let mut records: Vec<_> = data
        .events
        .into_iter()
        .map(Record::Event)
        .chain(data.dumps.into_iter().map(Record::Mini))
        .chain(data.live_dumps.into_iter().map(Record::Live))
        .chain(data.wer.into_iter().map(Record::Wer))
        .map(|record| (record.kind(), record))
        .collect();
    // Process later anchors first: the window reaches farther into the past.
    records.sort_by(|(ka, a), (kb, b)| {
        (ka, Reverse(a.time()), a.source())
            .cmp(&(kb, Reverse(b.time()), b.source()))
            .then_with(|| a.compare_copies(b))
    });
    records.dedup_by(|(_, a), (_, b)| a.time() == b.time() && a.source() == b.source());

    let mut times: BTreeMap<Kind, BTreeMap<Time, usize>> = BTreeMap::new();
    let mut groups: Vec<Group> = Vec::new();
    for (kind, record) in records {
        if kind == Kind::Normal {
            report.summary.normal_shutdown_count += 1;
        } else if kind != Kind::Power
            && let Some(group) = times
                .values()
                .find_map(|map| nearest(map, record.time()))
                .and_then(|index| groups.get_mut(index))
        {
            group.related.push(record);
            continue;
        }
        match kind {
            Kind::Context | Kind::Normal => {
                match record {
                    Record::Event(e) => report.ungrouped_events.push(e),
                    Record::Mini(d) | Record::Live(d) => report.ungrouped_dumps.push(d),
                    Record::Wer(w) => report.ungrouped_wer.push(w),
                }
                continue;
            }
            Kind::Power | Kind::BugCheck | Kind::Live | Kind::Whea18 => {
                times
                    .entry(kind)
                    .or_default()
                    .insert(record.time(), groups.len());
            }
            _ => {}
        }
        groups.push(Group {
            anchor: record,
            related: Vec::new(),
        });
    }
    report.incidents = groups.into_iter().map(Group::incident).collect();
    report.incidents.sort_by(|a, b| {
        b.timestamp_utc
            .cmp(&a.timestamp_utc)
            .then_with(|| a.id.cmp(&b.id))
    });
    // Keep both records even in the unlikely case of a fingerprint collision.
    for ties in report.incidents.chunk_by_mut(|a, b| a.id == b.id) {
        for (index, incident) in ties.iter_mut().enumerate() {
            if index > 0 {
                incident.id.push_str(&format!("/{index}"));
            }
            *report
                .summary
                .by_category
                .entry(incident.category)
                .or_default() += 1;
        }
    }
    report
}

impl Group {
    fn records(&self) -> impl Iterator<Item = &Record> {
        std::iter::once(&self.anchor).chain(&self.related)
    }

    fn stop_code(&self) -> Option<u32> {
        // Kernel-Power logs decimal codes. BugCheck uses 0x-prefixed hex,
        // while a WER signature such as "116" is hex even without 0x.
        self.records()
            .find_map(|r| match r.kind() {
                Kind::Power | Kind::BugCheck => r
                    .field("BugcheckCode")
                    .and_then(number)
                    .and_then(|code| u32::try_from(code).ok())
                    .filter(|&code| code != 0),
                _ => None,
            })
            .or_else(|| {
                self.records().find_map(|r| match r {
                    Record::Mini(d) => d.bugcheck_code.filter(|&code| code != 0),
                    Record::Wer(w) if w.event_type.eq_ignore_ascii_case("BlueScreen") => {
                        w.code.as_deref().and_then(hex).filter(|&code| code != 0)
                    }
                    _ => None,
                })
            })
    }

    fn preceding(&self, matches: impl Fn(&Record) -> bool) -> Option<&Record> {
        self.related
            .iter()
            .filter(|r| r.time() <= self.anchor.time() && matches(r))
            .max_by_key(|r| r.time())
    }

    fn device_or_file(&self, source: &Record) -> Option<String> {
        if !matches!(source, Record::Wer(_)) {
            return source.device();
        }
        // WER often records the incident slightly later than WATCHDOG. Prefer
        // the matching file or driver to the archive directory in the table.
        let power = self.anchor.kind() == Kind::Power;
        self.records()
            .filter(|r| !power || r.time() <= self.anchor.time())
            .filter_map(|r| {
                let rank = match r {
                    Record::Live(d) if d.bugcheck_code == source.live_code() => 0,
                    Record::Live(d) if d.bugcheck_code.is_none() => 1,
                    _ if r.kind() == Kind::Driver => 2,
                    _ => return None,
                };
                Some((rank, (r.time() - source.time()).abs(), r))
            })
            .min_by_key(|&(rank, delta, _)| (rank, delta))
            .and_then(|(_, _, r)| r.device())
            .or_else(|| source.device())
    }

    fn classify(&self) -> (IncidentCategory, Option<&Record>, bool) {
        use IncidentCategory::*;
        let anchor = Some(&self.anchor);
        match self.anchor.kind() {
            Kind::BugCheck => return (Bsod, None, false),
            Kind::Live | Kind::Driver => return (GpuTdr, anchor, false),
            Kind::Whea | Kind::Whea18 => return (WheaHardwareError, anchor, false),
            Kind::Storage => return (StorageResetError, anchor, false),
            _ => {}
        }
        // Only KP41 remains. A crash in the whole window wins over a button
        // press. The other branches only consider events up to the transition.
        if self
            .anchor
            .field("BugcheckCode")
            .and_then(number)
            .is_some_and(|n| n != 0)
            || self
                .related
                .iter()
                .any(|r| r.kind() == Kind::BugCheck || matches!(r, Record::Mini(_)))
        {
            return (Bsod, None, false);
        }
        let gpu = self.preceding(|r| r.kind() == Kind::Driver || r.live_code() == Some(0x141));
        if self
            .anchor
            .field("PowerButtonTimestamp")
            .and_then(number)
            .is_some_and(|n| n != 0)
        {
            return (ForcedPowerOff, gpu, gpu.is_some());
        }
        let pcie = self.preceding(
            |r| matches!(r, Record::Event(e) if e.event_id == 17 && r.kind() == Kind::Whea),
        );
        if let Some(record) = gpu.or(pcie) {
            return (PowerDropGpuTimeout, Some(record), false);
        }
        if let Some(whea) = self.preceding(|r| r.kind() == Kind::Whea18) {
            return (WheaHardwareError, Some(whea), false);
        }
        (SuddenPowerLoss, None, false)
    }

    fn incident(self) -> Incident {
        use IncidentCategory::*;
        let (category, source, extra_gpu) = self.classify();
        let mut tags = vec![DiagnosticTag::from(category)];
        if extra_gpu {
            tags.push(DiagnosticTag::GpuTdr);
        }
        let severity = match category {
            GpuTdr => Severity::Warn,
            WheaHardwareError if self.anchor.kind() == Kind::Whea => Severity::Warn,
            StorageResetError if matches!(&self.anchor, Record::Event(e) if e.level >= 3) => {
                Severity::Warn
            }
            _ => Severity::Fail,
        };
        let stop = (category == Bsod).then(|| self.stop_code()).flatten();
        let primary_code = match category {
            Bsod => stop
                .map(|code| format!("0x{code:08X}"))
                .unwrap_or_else(|| "BugCheck".into()),
            WheaHardwareError => match source {
                Some(Record::Event(e)) => format!("WHEA-{}", e.event_id),
                _ => "WHEA".into(),
            },
            StorageResetError | GpuTdr => match &self.anchor {
                Record::Event(e) => format!("{}-{}", e.provider, e.event_id),
                live => format!("LKE-{:X}", live.live_code().unwrap_or_default()),
            },
            _ => "KP41".into(),
        };
        let device_or_file = if category == Bsod {
            self.records()
                .find_map(|r| match r {
                    Record::Mini(d) => Some(d.file_name.clone()),
                    _ => None,
                })
                .or_else(|| {
                    self.records()
                        .find_map(|r| r.field("DumpFile").map(str::to_owned))
                })
        } else {
            source.and_then(|r| self.device_or_file(r))
        };
        let mut incident = Incident {
            id: self.anchor.id(),
            timestamp_utc: self.anchor.time(),
            category,
            severity,
            tags,
            primary_code,
            bugcheck_name: stop.and_then(bugcheck_name).map(str::to_owned),
            device_or_file,
            related_events: Vec::new(),
            related_dumps: Vec::new(),
            related_wer: Vec::new(),
        };
        for record in std::iter::once(self.anchor).chain(self.related) {
            match record {
                Record::Event(e) => incident.related_events.push(e),
                Record::Mini(d) | Record::Live(d) => incident.related_dumps.push(d),
                Record::Wer(w) => incident.related_wer.push(w),
            }
        }
        incident
    }
}

#[cfg(test)]
mod tests;
