//! Exercise the decoder and incident engine together using inert evidence.
use std::collections::BTreeSet;

use diag_events::{EventXmlError, Evidence, correlate, parse_event_xml};
use diag_model::{IncidentCategory, RawEventRecord};

fn xml(provider: &str, event: u32, id: u64, time: &str, body: &str) -> String {
    format!(
        "<Event><System><Provider Name='{provider}'/><EventID>{event}</EventID>\
        <TimeCreated SystemTime='{time}'/><EventRecordID>{id}</EventRecordID>\
        </System><EventData>{body}</EventData></Event>"
    )
}

const MIDNIGHT: &str = "2026-01-01T00:00:00+08:00";

#[test]
fn truncated_and_entity_bearing_xml_cannot_create_partial_evidence() {
    let good = xml("disk", 153, 77, MIDNIGHT, "<Data>磁碟&amp;一</Data>");
    assert_eq!(
        parse_event_xml(&good, false).unwrap().fields["DeviceName"],
        "磁碟&一"
    );
    for (end, _) in good.char_indices() {
        assert!(parse_event_xml(&good[..end], true).is_err(), "end={end}");
    }
    for bad in [
        good.replace("磁碟&amp;一", "&unknown;"),
        good.replace("磁碟&amp;一", "&#x110000;"),
        good.replace("磁碟&amp;一", "&#xD800;"),
        good.replace("<EventID>153", "<EventID>4294967296"),
        good.replace("</System>", "<EventID>7</EventID></System>"),
        good.replace("</Data>", "</EventData>"),
        format!(
            "<!DOCTYPE Event [<!ENTITY a 'text'><!ENTITY b '&a;&a;'>]>{}",
            good.replace("磁碟&amp;一", "&b;")
        ),
    ] {
        assert!(
            matches!(
                parse_event_xml(&bad, true),
                Err(EventXmlError::InvalidXml(_))
            ),
            "{bad}"
        );
    }
}

#[test]
fn cdata_and_insertion_labels_cannot_override_system_record_identity() {
    let body = "<Data Name='EventRecordID'>456</Data><Data Name='DeviceName'>\
        <![CDATA[</Data><EventID>41</EventID><Data>]]></Data>";
    let source = xml("disk", 153, 123, MIDNIGHT, body);
    let decoded = parse_event_xml(&source, true).unwrap();
    assert_eq!(decoded.event_id, 153);
    assert_eq!(decoded.fields["EventRecordID"], "123");
    assert_eq!(
        decoded.fields["DeviceName"],
        "</Data><EventID>41</EventID><Data>"
    );
    assert_eq!(decoded.raw_xml.as_deref(), Some(source.as_str()));
    assert!(matches!(
        parse_event_xml(&xml("unknown", 153, 123, MIDNIGHT, body), true),
        Err(EventXmlError::NotWhitelisted)
    ));
}

#[test]
fn new_year_window_respects_single_filetime_ticks_across_offsets() {
    let mut events = vec![
        parse_event_xml(
            &xml("Microsoft-Windows-Kernel-Power", 41, 1, MIDNIGHT, ""),
            true,
        )
        .unwrap(),
    ];
    for (id, time) in [
        (2, "2025-12-31T23:58:59.9999999+08:00"),
        (3, "2025-12-31T15:59:00.0000000Z"),
        (4, "2026-01-01T01:00:10.0000000+09:00"),
        (5, "2026-01-01T00:00:10.0000001+08:00"),
    ] {
        events.push(parse_event_xml(&xml("disk", 153, id, time, ""), true).unwrap());
    }
    events.reverse();
    let r = correlate(Evidence {
        events,
        ..Evidence::default()
    });
    assert_eq!(r.incidents.len(), 3);
    let ids = |list: &[RawEventRecord]| -> BTreeSet<u64> {
        list.iter()
            .map(|e| e.fields["EventRecordID"].parse().unwrap())
            .collect()
    };
    assert_eq!(r.incidents[1].category, IncidentCategory::SuddenPowerLoss);
    assert_eq!(
        ids(&r.incidents[1].related_events),
        BTreeSet::from([1, 3, 4])
    );
    assert_eq!(ids(&r.incidents[0].related_events), BTreeSet::from([5]));
    assert_eq!(ids(&r.incidents[2].related_events), BTreeSet::from([2]));
}

#[test]
fn disk_burst_deduplicates_copies_without_losing_distinct_record_ids() {
    const COUNT: u64 = 4096;
    let mut events = Vec::with_capacity(2 * COUNT as usize);
    for id in 1..=COUNT {
        let raw = xml("disk", 153, id, MIDNIGHT, r"<Data>\Device\Harddisk0</Data>");
        let mut event = parse_event_xml(&raw, true).unwrap();
        events.push(event.clone());
        event.raw_xml = None;
        events.push(event);
    }
    events.reverse();
    let report = correlate(Evidence {
        events,
        ..Evidence::default()
    });
    let unique: BTreeSet<_> = report.incidents.iter().map(|i| &i.id).collect();
    assert_eq!(unique.len(), COUNT as usize);
    assert_eq!(report.incidents.len(), unique.len());
    assert!(
        report
            .incidents
            .iter()
            .all(|i| i.category == IncidentCategory::StorageResetError
                && i.related_events.len() == 1
                && i.related_events[0].raw_xml.is_some())
    );
}
