//! Processor WHEA attribution uses hardware APIC identity, not a Windows
//! logical index or the last core that happened to be scheduled.
use super::invalid;
use chrono::{DateTime, Utc};
use diag_model::{CpuTopologyMap, DegradationAnomaly};
use std::{
    collections::{BTreeSet, VecDeque},
    io,
    time::SystemTime,
};

fn apic_value(s: &str) -> Option<u32> {
    let s = s.trim();
    let number = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        s.parse().ok()?
    };
    (number != u32::MAX).then_some(number)
}

fn owner(topology: &CpuTopologyMap, apic_id: u32) -> Option<usize> {
    let mut matching = topology
        .cores
        .iter()
        .filter(|core| core.apic_ids.contains(&apic_id));
    let core = matching.next()?;
    matching.next().is_none().then_some(core.core_index)
}

pub fn parse_whea_processor_event(
    xml: &str,
    topology: &CpuTopologyMap,
) -> io::Result<Option<DegradationAnomaly>> {
    let record = diag_events::decode_channel_xml(xml).map_err(|_| invalid("WHEA:MalformedXml"))?;
    if !["Microsoft-Windows-WHEA-Logger", "WHEA-Logger"]
        .iter()
        .any(|name| record.provider.eq_ignore_ascii_case(name))
        || record
            .channel
            .as_deref()
            .is_some_and(|name| !name.eq_ignore_ascii_case("System"))
    {
        return Ok(None);
    }
    let kind = match record.event_id {
        19 => "WheaCorrected19",
        18 => "WheaFatal18",
        _ => return Ok(None),
    };
    let field = |name: &str| {
        record
            .fields
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    let apic_id = field("ApicId").and_then(apic_value);
    let physical_core = apic_id.and_then(|id| owner(topology, id));
    let mut detail = format!("WHEA-Logger {}", record.event_id);
    for key in ["ErrorType", "ErrorSource", "MCABank", "MciStat"] {
        if let Some(value) = field(key).map(str::trim).filter(|s| !s.is_empty()) {
            let text: String = value.chars().filter(|c| !c.is_control()).take(64).collect();
            detail.push_str(&format!(" {key}={text}"));
        }
    }
    if physical_core.is_none() {
        detail.push_str(" APIC unmapped");
    }
    Ok(Some(DegradationAnomaly {
        timestamp_utc: record.timestamp_utc,
        kind: kind.into(),
        detail,
        physical_core,
        apic_id,
        channel: Some("System".into()),
        event_record_id: record.event_record_id,
        ..Default::default()
    }))
}

struct Window {
    start: DateTime<Utc>,
    ids: BTreeSet<(u64, DateTime<Utc>)>,
    order: VecDeque<(u64, DateTime<Utc>)>,
}

impl Window {
    fn new(start: DateTime<Utc>) -> Self {
        Self {
            start,
            ids: BTreeSet::new(),
            order: VecDeque::new(),
        }
    }
    fn accept(&mut self, event: &DegradationAnomaly, now: DateTime<Utc>) -> bool {
        if !(self.start..=now).contains(&event.timestamp_utc) {
            return false;
        }
        // EvtSubscribe is forward-only. Retain a limited duplicate window
        // also keyed by creation time, since clearing a log can reuse IDs.
        if let Some(id) = event.event_record_id {
            let key = (id, event.timestamp_utc);
            if !self.ids.insert(key) {
                return false;
            }
            self.order.push_back(key);
            if self.order.len() > 4096
                && let Some(old) = self.order.pop_front()
            {
                self.ids.remove(&old);
            }
        }
        true
    }
}

pub struct WheaMonitor {
    feed: diag_events::WheaSubscription,
    window: Window,
}
impl WheaMonitor {
    pub fn new(started_at_utc: DateTime<Utc>) -> io::Result<Self> {
        Ok(Self {
            feed: diag_events::WheaSubscription::new(started_at_utc)?,
            window: Window::new(started_at_utc),
        })
    }
    pub fn poll(&mut self, topology: &CpuTopologyMap) -> io::Result<Vec<DegradationAnomaly>> {
        let mut entries = Vec::new();
        self.poll_into(topology, &mut entries)?;
        Ok(entries)
    }
    /// Accepted evidence remains with the caller even if a later packet fails.
    pub fn poll_into(
        &mut self,
        topology: &CpuTopologyMap,
        entries: &mut Vec<DegradationAnomaly>,
    ) -> io::Result<()> {
        self.feed.drain(|xml| {
            if let Some(event) = parse_whea_processor_event(xml, topology)?
                && self.window.accept(&event, SystemTime::now().into())
            {
                entries.push(event);
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::PhysicalCoreInfo;

    // Reduced real provider schema and field values (private machine data omitted).
    // https://learn.microsoft.com/en-us/answers/questions/3916853/warning-in-event-viewer-event-19-whea-logger
    const CORRECTED: &str = r#"<Event xmlns="http://schemas.microsoft.com/win/2004/08/events/event">
        <System>
            <Provider Name="Microsoft-Windows-WHEA-Logger" Guid="{c26c4f3c-3f66-4e99-8f8a-39405cfed220}"/>
            <EventID>19</EventID><Version>0</Version><Level>3</Level>
            <TimeCreated SystemTime="2025-01-19T13:45:57.7471850Z"/>
            <EventRecordID>41978</EventRecordID><Channel>System</Channel>
        </System>
        <EventData><Data Name="ErrorSource">1</Data><Data Name="ApicId">10</Data>
            <Data Name="MCABank">0</Data><Data Name="MciStat">0x8000004000010005</Data>
            <Data Name="ErrorType">12</Data>
        </EventData></Event>"#;

    fn topology() -> CpuTopologyMap {
        CpuTopologyMap {
            cores: vec![PhysicalCoreInfo {
                core_index: 2,
                apic_ids: vec![9, 10],
                logical_processor_ids: vec![4, 5],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn corrected_and_fatal_use_apic_not_logical_indices() {
        let parse = |xml: &str| {
            parse_whea_processor_event(xml, &topology())
                .unwrap()
                .unwrap()
        };
        let corrected = parse(CORRECTED);
        assert_eq!(corrected.kind, "WheaCorrected19");
        assert!(corrected.detail.contains("ErrorType=12"));
        assert_eq!(
            (corrected.physical_core, corrected.apic_id),
            (Some(2), Some(10))
        );
        assert_eq!(corrected.channel.as_deref(), Some("System"));
        assert_eq!(corrected.event_record_id, Some(41978));
        let fatal = parse(
            &CORRECTED
                .replace(">19<", ">18<")
                .replace("ApicId", "APICID")
                .replace(">10<", ">0x0a<"),
        );
        assert_eq!(fatal.kind, "WheaFatal18");
        assert_eq!(fatal.physical_core, Some(2));
        assert_eq!(parse(&CORRECTED.replace(">10<", ">4<")).physical_core, None);
        assert_eq!(
            parse(&CORRECTED.replace("ApicId", "ProcessorNumber")).apic_id,
            None
        );
        let mut ambiguous = topology();
        ambiguous.cores.push(PhysicalCoreInfo {
            core_index: 0,
            apic_ids: vec![10],
            ..Default::default()
        });
        assert!(
            parse_whea_processor_event(CORRECTED, &ambiguous)
                .unwrap()
                .unwrap()
                .physical_core
                .is_none()
        );
    }

    #[test]
    fn stale_future_replayed_and_unrelated_events_are_excluded() {
        for xml in [
            CORRECTED.replace(">19<", ">17<"),
            CORRECTED.replace(">System<", ">Application<"),
            CORRECTED.replace("WHEA-Logger", "AnotherSource"),
        ] {
            assert!(
                parse_whea_processor_event(&xml, &topology())
                    .unwrap()
                    .is_none()
            );
        }
        let mut event = parse_whea_processor_event(CORRECTED, &topology())
            .unwrap()
            .unwrap();
        let start = event.timestamp_utc;
        let mut window = Window::new(start);
        let step = chrono::TimeDelta::microseconds(1);
        assert!(!window.accept(&event, start - step));
        event.timestamp_utc = start - step;
        assert!(!window.accept(&event, start));
        event.timestamp_utc = start;
        assert!(window.accept(&event, start));
        assert!(!window.accept(&event, start + step));
        event.event_record_id = Some(41979);
        assert!(window.accept(&event, start + step));
        assert!(parse_whea_processor_event("<bad/>", &topology()).is_err());
    }
}
