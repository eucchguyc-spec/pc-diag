//! Narrow channel queries for session windows and full-snapshot GPU evidence.
use super::{Evidence, artifacts, decode_channel_xml, visit_channel_xml};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use diag_model::{RawEventRecord, WerReportSummary};
use std::{env, path::PathBuf};

const APPLICATION_WER: &str = "Provider[@Name='Windows Error Reporting'] and EventID=1001";

fn channel_events(
    channel: &str,
    selector: &str,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
    data: &mut Evidence,
    mut visit: impl FnMut(&mut Evidence, RawEventRecord),
) {
    // Truncate only the lower bound in XPath. Apply the full precision,
    // inclusive bounds in Rust, including for sub-millisecond events.
    let start = since.to_rfc3339_opts(SecondsFormat::Millis, true);
    let query = format!("*[System[({selector}) and TimeCreated[@SystemTime >= '{start}']]]");
    let result = visit_channel_xml(channel, &query, |xml| {
        let event = match xml {
            Ok(xml) => decode_channel_xml(&xml).map_err(|_| "XML".to_owned()),
            Err(err) => Err(format!("0x{:08X}", err.code().0)),
        };
        match event {
            Ok(e) if (since..=until).contains(&e.timestamp_utc) => visit(data, e),
            Ok(_) => {}
            Err(code) => data
                .collection_errors
                .push(format!("{channel}:Event:{code}")),
        }
    });
    if let Err((op, err)) = result {
        data.collection_errors
            .push(format!("{channel}:{op}:0x{:08X}", err.code().0));
    }
}

fn gpu_code(value: &str) -> Option<&'static str> {
    let code = value.trim();
    let digits = code
        .strip_prefix("0x")
        .or_else(|| code.strip_prefix("0X"))
        .unwrap_or(code);
    match digits.trim_start_matches('0') {
        "141" => Some("141"),
        "117" => Some("117"),
        "193" => Some("193"),
        _ => None,
    }
}

fn application_code(event: &RawEventRecord) -> Option<&'static str> {
    if event.event_id != 1001
        || !event
            .provider
            .eq_ignore_ascii_case("Windows Error Reporting")
        || !event
            .fields
            .get("EventName")?
            .eq_ignore_ascii_case("LiveKernelEvent")
    {
        return None;
    }
    gpu_code(event.fields.get("P1")?)
}

fn signature(value: &str) -> &str {
    let value = value.trim();
    value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value)
        .trim_start_matches('0')
}

fn add_report(data: &mut Evidence, archive_count: usize, event: RawEventRecord) {
    let Some(code) = application_code(&event) else {
        return;
    };
    // P1 in Application is Sig[0] in Report.wer. Shift the four hardware
    // parameters to agree with our file parser. Never copy paths, user IDs,
    // attached files, report text, or arbitrary provider fields.
    let mut params = std::collections::BTreeMap::new();
    for n in 1..=4 {
        if let Some(value) = event
            .fields
            .get(&format!("P{}", n + 1))
            .filter(|v| !v.trim().is_empty())
        {
            params.insert(format!("P{n}"), value.clone());
        }
    }
    let mut matches = data.wer.iter_mut().take(archive_count).filter(|archive| {
        archive.event_type.eq_ignore_ascii_case("LiveKernelEvent")
            && archive.code.as_deref().and_then(gpu_code) == Some(code)
            && (event.timestamp_utc - archive.timestamp_utc).abs() <= TimeDelta::seconds(2)
            && params.iter().all(|(key, v)| {
                archive
                    .params
                    .get(key)
                    .filter(|x| !x.trim().is_empty())
                    .is_none_or(|x| signature(v).eq_ignore_ascii_case(signature(x)))
            })
    });
    if let Some(archive) = matches.next() {
        // A duplicate identified by the existing archive join can expose
        // both native destinations. Do not link ambiguous archive matches.
        if matches.next().is_some() || event.channel.is_none() || event.event_record_id.is_none() {
            return;
        }
        if archive.event_record_id.is_none() {
            archive.channel = event.channel;
            archive.event_record_id = event.event_record_id;
            return;
        }
        if archive.channel == event.channel && archive.event_record_id == event.event_record_id {
            return;
        }
        // A different Application record with the same signature must not
        // overwrite the first link or disappear into the same archive.
    }
    let archive_name = match event.event_record_id {
        Some(id) => format!("Application:1001:{id}"),
        None => format!("Application:1001:{code}"),
    };
    data.wer.push(WerReportSummary {
        archive_name,
        channel: event.channel,
        event_record_id: event.event_record_id,
        file_path: None,
        timestamp_utc: event.timestamp_utc,
        event_type: "LiveKernelEvent".into(),
        code: Some(code.into()),
        params,
    });
}

pub(crate) fn supplement_wer(since: DateTime<Utc>, until: DateTime<Utc>, data: &mut Evidence) {
    // Compare each Application event only against file-backed reports. Two
    // distinct EventRecordIDs can name separate events in the same second.
    let archive_count = data.wer.len();
    channel_events(
        "Application",
        APPLICATION_WER,
        since,
        until,
        data,
        |data, event| add_report(data, archive_count, event),
    );
}

/// Retain WER's actual event timestamp when the archive is available.
/// The Application log is a second source for hosts without a WER archive.
pub fn session_window(since: DateTime<Utc>, until: DateTime<Utc>) -> Evidence {
    let mut data = Evidence::default();
    if since > until {
        data.collection_errors.push("Window:ClockRegression".into());
        return data;
    }
    channel_events(
        "System",
        "EventID=4101 or EventID=129 or EventID=153",
        since,
        until,
        &mut data,
        |data, e| data.events.push(e),
    );
    channel_events(
        "Application",
        APPLICATION_WER,
        since,
        until,
        &mut data,
        |data, mut e| {
            if matches!(application_code(&e), Some("141" | "117")) {
                e.fields.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "EventRecordID" | "EventName" | "P1" | "P2" | "P3" | "P4" | "P5"
                    )
                });
                data.events.push(e);
            }
        },
    );
    let program_data =
        PathBuf::from(env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into()));
    artifacts::collect_wer(&program_data, since, until, &mut data);
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    fn application(code: &str) -> RawEventRecord {
        decode_channel_xml(&format!(
            r#"<Event><System><Provider Name="Windows Error Reporting"/>
            <EventID>1001</EventID><EventRecordID>73</EventRecordID><Channel>Application</Channel><Level>4</Level>
            <TimeCreated SystemTime="2026-05-01T00:00:02Z"/></System>
            <EventData><Data Name="EventName">LiveKernelEvent</Data>
            <Data Name="P1">{code}</Data><Data Name="P2">0000f00d</Data>
            <Data Name="P5">0001</Data><Data Name="StorePath">private</Data>
            <Data Name="P6">private</Data></EventData></Event>"#
        ))
        .unwrap()
    }

    #[test]
    fn snapshot_supplement_limits_provider_codes_and_fields() {
        let mut data = Evidence::default();
        for code in ["141", "0x117", "193", "116", "124", "1", ""] {
            add_report(&mut data, 0, application(code));
        }
        for (key, value) in [("EventName", "BlueScreen"), ("P1", "141xyz")] {
            let mut event = application("141");
            event.fields.insert(key.into(), value.into());
            add_report(&mut data, 0, event);
        }
        let mut event = application("141");
        event.provider = "BugCheck".into();
        add_report(&mut data, 0, event);
        assert_eq!(
            data.wer
                .iter()
                .filter_map(|r| r.code.as_deref())
                .collect::<Vec<_>>(),
            ["141", "117", "193"]
        );
        assert_eq!(data.wer[0].archive_name, "Application:1001:73");
        assert_eq!(data.wer[0].channel.as_deref(), Some("Application"));
        assert_eq!(data.wer[0].event_record_id, Some(73));
        assert!(data.wer[0].file_path.is_none());
        assert_eq!(data.wer[0].params.len(), 2);
        assert_eq!(data.wer[0].params["P1"], "0000f00d");
        assert_eq!(data.wer[0].params["P4"], "0001");
    }

    #[test]
    fn same_signature_different_application_ids_keep_independent_targets() {
        let mut data = Evidence::default();
        let first = application("141");
        let mut second = first.clone();
        second.event_record_id = Some(74);
        data.wer.push(WerReportSummary {
            archive_name: "LiveKernelEvent_141_A".into(),
            channel: None,
            event_record_id: None,
            file_path: Some(r"C:\WER\LiveKernelEvent_141_A\Report.wer".into()),
            timestamp_utc: first.timestamp_utc,
            event_type: "LiveKernelEvent".into(),
            code: Some("141".into()),
            params: Default::default(),
        });
        add_report(&mut data, 1, first.clone());
        add_report(&mut data, 1, first);
        add_report(&mut data, 1, second);
        assert_eq!(data.wer.len(), 2);
        assert_eq!(data.wer[0].event_record_id, Some(73));
        assert!(data.wer[0].file_path.is_some());
        assert_eq!(data.wer[1].event_record_id, Some(74));
        assert!(data.wer[1].file_path.is_none());
    }

    #[test]
    fn duplicate_archive_requires_time_code_and_compatible_signature() {
        let event = application("141");
        for (ms, code, signature, expected) in [
            (2000, "0X0141", "0xF00D", 1),
            (-2000, "141", "", 1),
            (2001, "141", "f00d", 2),
            (0, "141", "ffff", 2),
            (0, "117", "f00d", 2),
        ] {
            let mut data = Evidence::default();
            data.wer.push(WerReportSummary {
                archive_name: "LiveKernelEvent_141_archive".into(),
                channel: None,
                event_record_id: None,
                file_path: Some(r"C:\test\Report.wer".into()),
                timestamp_utc: event.timestamp_utc + TimeDelta::milliseconds(ms),
                event_type: "LiveKernelEvent".into(),
                code: Some(code.into()),
                params: [("P1".into(), signature.into())].into(),
            });
            add_report(&mut data, 1, event.clone());
            assert_eq!(data.wer.len(), expected);
            assert_eq!(data.wer[0].event_record_id, (expected == 1).then_some(73));
        }
    }
}
