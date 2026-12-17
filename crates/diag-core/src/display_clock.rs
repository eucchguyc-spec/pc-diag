//! UI-only time projection. Event identity, ordering, elapsed time and
//! serialized snapshots always use the original UTC instant.
use chrono::{DateTime, FixedOffset, Utc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayClock(pub bool);

impl DisplayClock {
    pub fn plain(self, stamp: DateTime<Utc>, format: &str) -> String {
        self.render(stamp, format, false)
    }
    pub fn tagged(self, stamp: DateTime<Utc>, format: &str) -> String {
        self.render(stamp, format, true)
    }
    fn render(self, stamp: DateTime<Utc>, format: &str, tag: bool) -> String {
        if self.0
            && let Some(zone) = local_offset(stamp)
        {
            return shifted(stamp, zone, format, tag);
        }
        let mut out = stamp.format(format).to_string();
        if tag || self.0 {
            out.push_str(" UTC");
        }
        out
    }
}

fn shifted(stamp: DateTime<Utc>, zone: FixedOffset, format: &str, tag: bool) -> String {
    let mut out = stamp.with_timezone(&zone).format(format).to_string();
    if tag {
        out.push(' ');
        out.push_str(&zone.to_string());
    }
    out
}

#[cfg(not(windows))]
fn local_offset(_: DateTime<Utc>) -> Option<FixedOffset> {
    None
}

#[cfg(windows)]
fn local_offset(stamp: DateTime<Utc>) -> Option<FixedOffset> {
    use std::{
        cell::RefCell,
        collections::BTreeMap,
        time::{Duration, Instant},
    };
    type Cache = (Instant, BTreeMap<i64, Option<FixedOffset>>);
    thread_local! {static CACHE:RefCell<Cache>=RefCell::new((Instant::now(),BTreeMap::new()));}
    // Keep the cache local to the renderer, exact to the second even at DST
    // transitions. No polling timer or OS lookup on every repeated paint.
    CACHE.with_borrow_mut(|(epoch, entries)| {
        if epoch.elapsed() > Duration::from_secs(60) || entries.len() >= 4096 {
            entries.clear();
            *epoch = Instant::now();
        }
        *entries
            .entry(stamp.timestamp())
            .or_insert_with(|| windows_offset(stamp))
    })
}

#[cfg(windows)]
fn windows_offset(stamp: DateTime<Utc>) -> Option<FixedOffset> {
    use chrono::{Datelike, NaiveDate, Timelike};
    use windows::Win32::{Foundation::SYSTEMTIME, System::Time::SystemTimeToTzSpecificLocalTimeEx};
    if !(1601..=30827).contains(&stamp.year()) {
        return None;
    }
    let utc = SYSTEMTIME {
        wYear: stamp.year() as u16,
        wMonth: stamp.month() as u16,
        wDay: stamp.day() as u16,
        wHour: stamp.hour() as u16,
        wMinute: stamp.minute() as u16,
        wSecond: stamp.second() as u16,
        ..Default::default()
    };
    let mut local = SYSTEMTIME::default();
    // SAFETY: None selects the current Windows dynamic time zone. Both
    // structures are initialized and disjoint for this synchronous call.
    unsafe { SystemTimeToTzSpecificLocalTimeEx(None, &utc, &mut local) }.ok()?;
    let wall = NaiveDate::from_ymd_opt(local.wYear.into(), local.wMonth.into(), local.wDay.into())?
        .and_hms_opt(
            local.wHour.into(),
            local.wMinute.into(),
            local.wSecond.into(),
        )?;
    let seconds = wall.and_utc().timestamp().checked_sub(stamp.timestamp())?;
    FixedOffset::east_opt(seconds.try_into().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projecting_across_midnight_preserves_fraction_and_exact_utc() {
        let stamp = DateTime::parse_from_rfc3339("2025-03-04T16:02:41.6439210Z")
            .unwrap()
            .to_utc();
        let fmt = "%F %T%.3f";
        assert_eq!(
            shifted(stamp, FixedOffset::east_opt(8 * 3600).unwrap(), fmt, true),
            "2025-03-05 00:02:41.643 +08:00"
        );
        assert_eq!(
            shifted(
                stamp,
                FixedOffset::west_opt(3 * 3600 + 1800).unwrap(),
                fmt,
                true
            ),
            "2025-03-04 12:32:41.643 -03:30"
        );
        assert_eq!(
            DisplayClock(false).tagged(stamp, fmt),
            "2025-03-04 16:02:41.643 UTC"
        );
        assert_eq!(stamp.timestamp_subsec_micros(), 643921);
    }
    #[cfg(windows)]
    #[test]
    fn out_of_range_dates_have_explicit_utc_fallback() {
        assert!(
            DisplayClock(true)
                .plain(DateTime::UNIX_EPOCH - chrono::TimeDelta::days(140000), "%F")
                .ends_with(" UTC")
        );
    }
}
