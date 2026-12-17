//! Build fixed provider+ID selectors from one table shared with the decoder.
//! A failed channel must not invalidate the others or Phase 1 evidence.
#[cfg(any(windows, test))]
use chrono::{DateTime, SecondsFormat, Utc};
use diag_model::{RawEventRecord, TimelineConfig};

pub(super) const CONFIG: &str = "Microsoft-Windows-Kernel-PnP/Configuration";
const SYSTEM: &str = "System";
const APP: &str = "Application";
const PNP: &str = "Microsoft-Windows-Kernel-PnP";
#[derive(Clone, Copy)]
enum Scope {
    Always,
    Crash,
    Churn,
}

pub(super) struct Selector {
    pub channel: &'static str,
    provider: &'static str,
    pub source: &'static str,
    ids: &'static [u32],
    scope: Scope,
}

use Scope::{Always, Churn, Crash};
const fn select(
    channel: &'static str,
    provider: &'static str,
    source: &'static str,
    ids: &'static [u32],
    scope: Scope,
) -> Selector {
    Selector {
        channel,
        provider,
        source,
        ids,
        scope,
    }
}

// Some System providers have a classic source as well as a manifest name.
// Only USB hub warnings/errors are selected by level instead of event ID.
const SELECTORS: &[Selector] = &[
    select(SYSTEM, "User32", "User32", &[1074], Always),
    select(
        SYSTEM,
        "Microsoft-Windows-Kernel-General",
        "Kernel-General",
        &[12, 13],
        Always,
    ),
    select(
        SYSTEM,
        "Microsoft-Windows-Kernel-Boot",
        "Kernel-Boot",
        &[27],
        Always,
    ),
    select(
        SYSTEM,
        "Microsoft-Windows-Kernel-Power",
        "Kernel-Power",
        &[42, 506, 107, 507],
        Always,
    ),
    select(
        SYSTEM,
        "Microsoft-Windows-Power-Troubleshooter",
        "Power-Troubleshooter",
        &[1],
        Always,
    ),
    select(
        SYSTEM,
        "Microsoft-Windows-WindowsUpdateClient",
        "WindowsUpdateClient",
        &[19, 20, 43],
        Always,
    ),
    select(
        "Setup",
        "Microsoft-Windows-Servicing",
        "Servicing",
        &[2, 4],
        Always,
    ),
    select(
        SYSTEM,
        "Microsoft-Windows-UserPnp",
        "UserPnp",
        &[20001],
        Always,
    ),
    select(CONFIG, PNP, "Kernel-PnP", &[400, 410], Always),
    select(SYSTEM, "Service Control Manager", "SCM", &[7045], Always),
    select(APP, "Application Error", "AppError", &[1000], Crash),
    select(APP, "Application Hang", "AppHang", &[1002], Crash),
    select(CONFIG, PNP, "Kernel-PnP", &[411, 420], Churn),
    select(SYSTEM, PNP, "Kernel-PnP", &[219], Churn),
    select(SYSTEM, "Kernel-PnP", "Kernel-PnP", &[219], Churn),
    select(SYSTEM, crate::umdf::FRAMEWORK, "UMDF", &[10118], Churn),
    select(
        SYSTEM,
        "Microsoft-Windows-USB-USBHUB3",
        "USBHUB3",
        &[],
        Churn,
    ),
    select(SYSTEM, "USBHUB3", "USBHUB3", &[], Churn),
];

impl Selector {
    fn enabled(&self, config: &TimelineConfig) -> bool {
        match self.scope {
            Always => true,
            Crash => config.include_app_crashes,
            Churn => config.include_usb_churn,
        }
    }

    fn matches(&self, e: &RawEventRecord, config: &TimelineConfig) -> bool {
        self.enabled(config)
            && self.provider.eq_ignore_ascii_case(&e.provider)
            && e.channel
                .as_ref()
                .is_none_or(|ch| ch.eq_ignore_ascii_case(self.channel))
            && if self.ids.is_empty() {
                matches!(e.level, 1..=3)
            } else {
                self.ids.contains(&e.event_id)
            }
    }
}

pub(super) fn selector(e: &RawEventRecord, config: &TimelineConfig) -> Option<&'static Selector> {
    SELECTORS.iter().find(|s| s.matches(e, config))
}

#[cfg(any(windows, test))]
fn query(channel: &'static str, since: DateTime<Utc>, config: &TimelineConfig) -> Option<String> {
    // Keep every XPath below the expression limit. Only static channel and
    // provider names reach XML; UTC is generated internally. As for the
    // session reader, filter both exact inclusive bounds after rendering.
    let start = since.to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut query = String::new();
    for s in SELECTORS
        .iter()
        .filter(|s| s.channel == channel && s.enabled(config))
    {
        let condition = if s.ids.is_empty() {
            "Level=1 or Level=2 or Level=3".into()
        } else {
            s.ids
                .iter()
                .map(|n| format!("EventID={n}"))
                .collect::<Vec<_>>()
                .join(" or ")
        };
        query.push_str(&format!("<Select Path='{channel}'>*[System[Provider[@Name='{}'] and ({condition}) and TimeCreated[@SystemTime &gt;= '{start}']]]</Select>",s.provider));
    }
    (!query.is_empty())
        .then(|| format!("<QueryList><Query Id='0' Path='{channel}'>{query}</Query></QueryList>"))
}

#[derive(Debug, Default)]
pub struct ActivityLog {
    pub records: Vec<RawEventRecord>,
    pub channel_warnings: Vec<String>,
}

#[cfg(any(windows, test))]
impl ActivityLog {
    fn accept(
        &mut self,
        channel: &str,
        record: RawEventRecord,
        config: &TimelineConfig,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) {
        if (since..=until).contains(&record.timestamp_utc)
            && selector(&record, config).is_some_and(|s| s.channel == channel)
        {
            self.records.push(record);
        }
    }
}

#[cfg(windows)]
pub fn collect_activity(days: u32, config: &TimelineConfig) -> ActivityLog {
    use crate::{decode_channel_xml, eventlog::channel_enabled, visit_channel_xml};
    let mut log = ActivityLog::default();
    let until = DateTime::<Utc>::from(std::time::SystemTime::now());
    let since = match crate::start_time(until, days) {
        Ok(value) => value,
        Err(e) => {
            log.channel_warnings.push(e.to_string());
            return log;
        }
    };
    for channel in [SYSTEM, "Setup", CONFIG, APP] {
        let Some(xpath) = query(channel, since, config) else {
            continue;
        };
        match channel_enabled(channel) {
            Ok(true) => {}
            Ok(false) => log.channel_warnings.push(format!("{channel}:Disabled")),
            Err(e) => log
                .channel_warnings
                .push(format!("{channel}:Config:0x{:08X}", e.code().0)),
        }
        // Configuration access is separate from event read access. Even if
        // disabled, try to retain any matching historical data.
        let mut problems = std::collections::BTreeMap::<String, usize>::new();
        let result = visit_channel_xml(channel, &xpath, |render| {
            let issue = match render {
                Ok(xml) => match decode_channel_xml(&xml) {
                    Ok(e) => {
                        log.accept(channel, e, config, since, until);
                        return;
                    }
                    Err(_) => "InvalidEventXml".into(),
                },
                Err(err) => format!("EvtRender:0x{:08X}", err.code().0),
            };
            *problems.entry(issue).or_default() += 1;
        });
        log.channel_warnings.extend(
            problems
                .into_iter()
                .map(|(reason, n)| format!("{channel}:{reason}={n}")),
        );
        if let Err((op, error)) = result {
            log.channel_warnings
                .push(format!("{channel}:{op}:0x{:08X}", error.code().0));
        }
    }
    log
}

#[cfg(not(windows))]
pub fn collect_activity(_: u32, _: &TimelineConfig) -> ActivityLog {
    ActivityLog {
        records: vec![],
        channel_warnings: vec!["EventLog:UnsupportedPlatform".to_owned()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selectors_gate_channels_and_recheck_full_precision_at_both_edges() {
        let since = DateTime::<Utc>::from_timestamp(1_700_000_000, 234_567_800).unwrap();
        let until = since + chrono::TimeDelta::days(7);
        let mut config = TimelineConfig::default();
        for s in SELECTORS {
            let request = query(s.channel, since, &config).unwrap();
            assert!(request.contains(s.provider));
            assert!(request.contains("2023-11-14T22:13:20.234Z"));
            for n in s.ids {
                assert!(request.contains(&format!("EventID={n}")));
            }
        }
        let mut log = ActivityLog::default();
        let tick = chrono::TimeDelta::nanoseconds(100);
        for at in [since - tick, since, until, until + tick] {
            let event = RawEventRecord {
                provider: "Microsoft-Windows-Servicing".into(),
                channel: Some("Setup".into()),
                event_record_id: Some(372),
                timestamp_utc: at,
                event_id: 2,
                level: 4,
                fields: Default::default(),
                raw_xml: None,
            };
            log.accept(SYSTEM, event.clone(), &config, since, until);
            log.accept("Setup", event, &config, since, until);
        }
        assert_eq!(log.records.len(), 2);
        config.include_app_crashes = false;
        config.include_usb_churn = false;
        assert!(query(APP, since, &config).is_none());
        let driver = query(CONFIG, since, &config).unwrap();
        assert!(driver.contains("EventID=410") && !driver.contains("EventID=411"));
        assert!(!query(SYSTEM, since, &config).unwrap().contains("USBHUB3"));
    }
}
