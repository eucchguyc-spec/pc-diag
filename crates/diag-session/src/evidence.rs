//! Compare observations around the capture. A pre-existing event in the
//! two-second overlap must not be attributed to a new recording.
use chrono::{DateTime, TimeDelta, Utc};
use diag_events::Evidence;
use diag_model::{RawEventRecord, SessionReport};

pub(crate) const PAD: TimeDelta = TimeDelta::seconds(2);

fn timeout_code(code: &str) -> Option<u32> {
    let value = code.trim();
    match value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value)
        .trim_start_matches('0')
    {
        "141" => Some(141),
        "117" => Some(117),
        _ => None,
    }
}

fn lke(e: &RawEventRecord) -> Option<u32> {
    if e.provider.eq_ignore_ascii_case("LiveKernelEvent") && matches!(e.event_id, 141 | 117) {
        return Some(e.event_id);
    }
    if e.provider.eq_ignore_ascii_case("Windows Error Reporting")
        && e.event_id == 1001
        && e.fields
            .get("EventName")?
            .eq_ignore_ascii_case("LiveKernelEvent")
    {
        return timeout_code(e.fields.get("P1")?);
    }
    None
}

// Match the file's Sig[1..4] to Application P2..P5. Two same-code
// reports from the same channel within one second are still distinct.
fn same_timeout(a: &RawEventRecord, b: &RawEventRecord) -> bool {
    let (app, file) = if a.event_id == 1001 { (a, b) } else { (b, a) };
    if app.event_id != 1001
        || !file.provider.eq_ignore_ascii_case("LiveKernelEvent")
        || lke(app).is_none()
        || lke(app) != lke(file)
        || (app.timestamp_utc - file.timestamp_utc).abs() > PAD
    {
        return false;
    }
    fn signature(v: &str) -> &str {
        let s = v.trim();
        s.strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s)
            .trim_start_matches('0')
    }
    (1..=4).all(|i| {
        app.fields
            .get(&format!("P{}", i + 1))
            .zip(file.fields.get(&format!("P{i}")))
            .is_none_or(|(x, y)| {
                x.trim().is_empty()
                    || y.trim().is_empty()
                    || signature(x).eq_ignore_ascii_case(signature(y))
            })
    })
}

#[derive(Default)]
pub(crate) struct Window {
    tdr: Vec<RawEventRecord>,
    disks: Vec<RawEventRecord>,
    incomplete: bool,
}

impl Window {
    pub(crate) fn read(
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        reasons: &mut Vec<String>,
    ) -> Self {
        Self::decode(diag_events::session_window(start - PAD, end), reasons)
    }

    fn decode(data: Evidence, reasons: &mut Vec<String>) -> Self {
        let incomplete = !data.permission_warnings.is_empty() || !data.collection_errors.is_empty();
        if !data.permission_warnings.is_empty() {
            reasons.push("WER:AccessDenied".into());
        }
        reasons.extend(data.collection_errors);
        let mut window = Self {
            incomplete,
            ..Default::default()
        };
        for record in data.events {
            let p = &record.provider;
            if (p.eq_ignore_ascii_case("Display") && record.event_id == 4101)
                || lke(&record).is_some()
            {
                window.tdr.push(record);
            } else if (p.eq_ignore_ascii_case("stornvme") && record.event_id == 129)
                || (p.eq_ignore_ascii_case("disk") && record.event_id == 153)
            {
                window.disks.push(record);
            }
        }
        for wer in data.wer {
            if !wer.event_type.eq_ignore_ascii_case("LiveKernelEvent") {
                continue;
            }
            let Some(code) = wer.code.as_deref().and_then(timeout_code) else {
                continue;
            };
            let mut fields = wer.params;
            if let Some(path) = wer.file_path {
                fields.insert("FilePath".into(), path);
            }
            fields.insert("Code".into(), code.to_string());
            fields.insert("Archive".into(), wer.archive_name);
            let file = RawEventRecord {
                provider: "LiveKernelEvent".into(),
                channel: wer.channel,
                event_record_id: wer.event_record_id,
                event_id: code,
                level: 0,
                timestamp_utc: wer.timestamp_utc,
                fields,
                raw_xml: None,
            };
            if !window.tdr.iter().any(|app| same_timeout(app, &file)) {
                window.tdr.push(file);
            }
        }
        window
    }

    pub(crate) fn apply(mut self, baseline: Self, report: &mut SessionReport) {
        let start = report.started_at_utc;
        let range = (start - PAD)..=(report.ended_at_utc + PAD);
        let retain = |records: &mut Vec<RawEventRecord>, old: &[RawEventRecord]| {
            records.retain(|e| {
                range.contains(&e.timestamp_utc)
                    && (!baseline.incomplete || e.timestamp_utc >= start)
                    && !old.iter().any(|prior| prior == e || same_timeout(prior, e))
            });
            records.sort_by_key(|e| e.timestamp_utc);
            records.dedup();
        };
        retain(&mut self.tdr, &baseline.tdr);
        retain(&mut self.disks, &baseline.disks);
        report.summary.silent_tdr_events = self.tdr;
        report.summary.session_storage_events = self.disks;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(provider: &str, id: u32, ms: i64) -> RawEventRecord {
        RawEventRecord {
            channel: None,
            event_record_id: None,
            timestamp_utc: DateTime::UNIX_EPOCH + TimeDelta::milliseconds(ms),
            provider: provider.into(),
            event_id: id,
            level: 2,
            fields: Default::default(),
            raw_xml: None,
        }
    }
    #[test]
    fn consecutive_distinct_timeouts_survive_the_archive_join() {
        let mut app = event("Windows Error Reporting", 1001, 20);
        app.fields.extend([
            ("EventName".into(), "LiveKernelEvent".into()),
            ("P1".into(), "141".into()),
            ("P2".into(), "0x0F".into()),
        ]);
        let mut file = event("LiveKernelEvent", 141, 0);
        file.fields.insert("P1".into(), "f".into());
        assert!(same_timeout(&app, &file));
        file.fields.insert("P1".into(), "a".into());
        assert!(!same_timeout(&app, &file));
        assert!(!same_timeout(&file, &event("LiveKernelEvent", 141, 1)));
    }

    #[test]
    fn only_new_bounded_provider_and_code_pairs() {
        let old = event("Display", 4101, -500);
        let baseline = Window {
            tdr: vec![old.clone()],
            ..Default::default()
        };
        let mut wer = event("Windows Error Reporting", 1001, 3000);
        wer.fields
            .insert("EventName".into(), "LiveKernelEvent".into());
        wer.fields.insert("P1".into(), "141".into());
        let mut data = Evidence {
            events: vec![
                old,
                wer,
                event("disk", 153, -2000),
                event("nvlddmkm", 153, 2),
                event("stornvme", 129, 3001),
                event("Display", 4101, -2001),
                event("LiveKernelEvent", 193, 0),
                event("LiveKernelEvent", 117, 777),
            ],
            ..Default::default()
        };
        data.wer.push(diag_model::WerReportSummary {
            file_path: None,
            channel: None,
            event_record_id: None,
            event_type: "LiveKernelEvent".into(),
            code: Some("0x141".into()),
            timestamp_utc: DateTime::UNIX_EPOCH + TimeDelta::seconds(2),
            archive_name: String::new(),
            params: Default::default(),
        });
        let mut report = SessionReport {
            ended_at_utc: DateTime::UNIX_EPOCH + TimeDelta::seconds(1),
            ..Default::default()
        };
        Window::decode(data, &mut vec![]).apply(baseline, &mut report);
        assert_eq!(
            report
                .summary
                .silent_tdr_events
                .iter()
                .map(lke)
                .collect::<Vec<_>>(),
            vec![Some(117), Some(141)]
        );
        assert_eq!(
            report.summary.session_storage_events,
            vec![event("disk", 153, -2000)]
        );
    }
}
