//! Read the retained Code Integrity events independently of the timeline.
//! A compatibility event (3087), failed HVCI check (3111) or protected page
//! hash failure (3074) cannot establish why the current setting is off.
//! No retained match is not evidence that every installed driver will load.
use diag_events::{channel_enabled, decode_channel_xml, visit_channel_xml};
use diag_model::HvciHistory;

const CHANNEL: &str = "Microsoft-Windows-CodeIntegrity/Operational";
const PROVIDER: &str = "Microsoft-Windows-CodeIntegrity";
const FILTER: &str = "*[System[Provider[@Name='Microsoft-Windows-CodeIntegrity'] \
                      and (EventID=3074 or EventID=3087 or EventID=3111)]]";

pub(super) fn read() -> HvciHistory {
    // Channel configuration and event access use different permissions.
    // A disabled channel can still contain useful historical records.
    let enabled = channel_enabled(CHANNEL).map_err(|e| e.code().0);
    let mut scan = Scan::default();
    let result = visit_channel_xml(CHANNEL, FILTER, |event| match event {
        Ok(xml) => scan.xml(&xml),
        Err(e) => scan.render_error(e.code().0),
    });
    scan.finish(enabled, result.map_err(|(op, e)| (op, e.code().0)))
}

/// Only file targets are evidence. Never attribute a check to the calling
/// process, display text, publisher or command line in a different field.
fn driver_name<'a>(key: &str, value: &'a str) -> Option<&'a str> {
    if ![
        "FileNameBuffer",
        "FileName",
        "File Name",
        "FilePath",
        "ImageFileName",
        "ImageName",
        "ImageNameBuffer",
        "ImagePath",
        "DriverFileName",
        "DriverName",
        "DriverNameBuffer",
        "DriverPath",
    ]
    .iter()
    .any(|k| key.eq_ignore_ascii_case(k))
    {
        return None;
    }
    let value = value.trim();
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    let name = value.rsplit(['\\', '/']).next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    (extension.eq_ignore_ascii_case("sys")
        && name.len() <= 255
        && !stem.trim_matches([' ', '.']).is_empty()
        && stem
            .chars()
            .all(|c| c.is_alphanumeric() || " ._()-+~$@#[]".contains(c)))
    .then_some(name)
}

// Keep memory bounded even for a channel full of repeated errors. The
// transport visits newest first. Count every match after the filename cap.
#[derive(Default)]
struct Scan {
    data: HvciHistory,
    latest: Option<(i64, u32)>,
    invalid: u64,
    render: u64,
    first_render_error: Option<i32>,
}

impl Scan {
    fn render_error(&mut self, code: i32) {
        self.render += 1;
        self.first_render_error.get_or_insert(code);
    }

    fn xml(&mut self, xml: &str) {
        let Ok(event) = decode_channel_xml(xml) else {
            self.invalid += 1;
            return;
        };
        if !event.provider.eq_ignore_ascii_case(PROVIDER) {
            return;
        }
        let count = match event.event_id {
            3087 => &mut self.data.events_3087,
            3111 => &mut self.data.events_3111,
            3074 => &mut self.data.events_3074,
            _ => return,
        };
        *count = count.saturating_add(1);
        let utc = event.timestamp_utc;
        let stamp = (utc.timestamp(), utc.timestamp_subsec_nanos());
        if self.latest.is_none_or(|old| stamp > old) {
            self.latest = Some(stamp);
            self.data.latest_utc = Some(utc.to_rfc3339());
        }
        let files = &mut self.data.driver_files;
        for (key, value) in &event.fields {
            if files.len() == 8 {
                break;
            }
            if let Some(name) = driver_name(key, value)
                && !files.iter().any(|s| {
                    s.chars()
                        .flat_map(char::to_lowercase)
                        .eq(name.chars().flat_map(char::to_lowercase))
                })
            {
                files.push(name.to_owned());
            }
        }
    }

    fn finish(
        mut self,
        enabled: Result<bool, i32>,
        result: Result<(), (&'static str, i32)>,
    ) -> HvciHistory {
        let warnings = &mut self.data.warnings;
        match enabled {
            Ok(true) => {}
            Ok(false) => warnings.push("CodeIntegrity:Disabled".into()),
            Err(code) => warnings.push(format!("CodeIntegrity:Config:0x{code:08X}")),
        }
        self.data.readable = result.is_ok() && self.invalid == 0 && self.render == 0;
        let scope = if self.latest.is_some() {
            "Partial"
        } else {
            "Unavailable"
        };
        if let Err((op, code)) = result {
            warnings.push(format!("CodeIntegrity:{scope}:{op}:0x{code:08X}"));
        }
        if let Some(code) = self.first_render_error {
            warnings.push(format!(
                "CodeIntegrity:{scope}:EvtRender={}:First=0x{code:08X}",
                self.render
            ));
        }
        if self.invalid != 0 {
            warnings.push(format!(
                "CodeIntegrity:{scope}:InvalidEventXml={}",
                self.invalid
            ));
        }
        self.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: u32, time: &str, file: &str) -> String {
        format!(
            r#"<Event><System><Provider Name="{PROVIDER}"/><EventID>{id}</EventID>
            <TimeCreated SystemTime="{time}"/></System><EventData>
            <Data Name="FileNameBuffer">{file}</Data>
            <Data Name="ProcessNameBuffer">\Device\Volume\Test\caller.sys</Data>
            </EventData></Event>"#
        )
    }

    const UTC: &str = "2026-04-15T12:00:00Z";

    #[test]
    fn targeted_counts_latest_utc_and_basename_only() {
        let mut scan = Scan::default();
        scan.xml(&event(
            3087,
            UTC,
            r"\Device\HarddiskVolume7\Windows\drivers\Legacy.SYS",
        ));
        scan.xml(&event(
            3111,
            "2026-04-15T20:00:00.250+08:00",
            "C:/driver/legacy.sys",
        ));
        scan.xml(&event(3074, UTC, "application.dll"));
        for id in [3076, 3077, 3089] {
            scan.xml(&event(id, "2026-04-16T12:00:00Z", "app-control.sys"));
        }
        scan.xml(&event(3111, UTC, "unrelated.sys").replace(PROVIDER, "Other"));
        let result = scan.finish(Ok(true), Ok(()));
        assert!(result.readable && result.warnings.is_empty());
        assert_eq!(
            (result.events_3087, result.events_3111, result.events_3074),
            (1, 1, 1)
        );
        assert_eq!(result.driver_files, ["Legacy.SYS"]);
        assert_eq!(
            result.latest_utc.as_deref(),
            Some("2026-04-15T12:00:00.250+00:00")
        );
    }

    #[test]
    fn filenames_are_limited_and_do_not_include_streams_or_control_text() {
        for value in [
            ".sys",
            "foo.sys:alt.sys",
            "bad\nname.sys",
            "hidden\u{202e}.sys",
            "foo.sys.exe",
        ] {
            assert_eq!(driver_name("FileName", value), None);
        }
        assert_eq!(
            driver_name("DriverName", r#""C:\private\Demo (1).sys""#),
            Some("Demo (1).sys")
        );
        let mut scan = Scan::default();
        scan.xml(&event(3087, UTC, "Ångström.SYS"));
        scan.xml(&event(3087, UTC, "ångström.sys"));
        for i in 0..16 {
            scan.xml(&event(3087, UTC, &format!(r"C:\private\driver{i}.sys")));
        }
        let result = scan.finish(Ok(false), Ok(()));
        assert_eq!(result.driver_files.len(), 8);
        assert_eq!(result.driver_files[1], "driver0.sys");
        assert_eq!(result.events_3087, 18);
        assert!(result.readable);
        assert_eq!(result.warnings, ["CodeIntegrity:Disabled"]);
    }

    #[test]
    fn empty_query_config_denial_and_read_denial_are_distinct() {
        let ok = Scan::default().finish(Ok(true), Ok(()));
        assert!(ok.readable && ok.warnings.is_empty() && ok.latest_utc.is_none());
        let denied = 0x80070005u32 as i32;
        let config = Scan::default().finish(Err(denied), Ok(()));
        assert!(config.readable);
        assert_eq!(config.warnings, ["CodeIntegrity:Config:0x80070005"]);
        let blocked = Scan::default().finish(Ok(true), Err(("EvtQuery", denied)));
        assert!(!blocked.readable);
        assert_eq!(
            blocked.warnings,
            ["CodeIntegrity:Unavailable:EvtQuery:0x80070005"]
        );
    }

    #[test]
    fn partial_read_keeps_matching_evidence_and_summarizes_faults() {
        let mut scan = Scan::default();
        scan.xml("<broken>");
        scan.render_error(5);
        scan.xml(&event(3111, UTC, r"\SystemRoot\kernel.sys"));
        scan.render_error(6);
        let result = scan.finish(Ok(true), Err(("EvtNext", 7)));
        assert!(!result.readable);
        assert_eq!(result.events_3111, 1);
        assert_eq!(result.driver_files, ["kernel.sys"]);
        assert_eq!(
            result.warnings,
            [
                "CodeIntegrity:Partial:EvtNext:0x00000007",
                "CodeIntegrity:Partial:EvtRender=2:First=0x00000005",
                "CodeIntegrity:Partial:InvalidEventXml=1",
            ]
        );
    }
}
