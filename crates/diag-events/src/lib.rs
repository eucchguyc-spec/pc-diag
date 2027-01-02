//! Read-only Windows evidence collection and deterministic incident classification.

mod artifacts;
mod correlation;
#[cfg(any(windows, test))]
mod devices;
mod event_slice;
mod eventlog;
mod pnp;
mod umdf;
pub mod wireless;
#[cfg(any(windows, test))]
pub use devices::{UsbPnpEvidence, collect_recent_usb_pnp_anomalies};
#[cfg(windows)]
pub use event_slice::{EventSliceError, export_event_slice_evtx};
pub use event_slice::{build_event_xpath, strip_extended_prefix, valid_channel};
#[cfg(windows)]
pub use eventlog::native::{WheaSubscription, visit_recent as visit_recent_channel_xml};
mod timeline;
pub use timeline::{
    ActivityLog, build_unified_timeline, classify_shutdown_origin, collect_activity,
    compute_anchor_deltas, compute_clusters, format_delta_ms,
};
#[cfg(windows)]
mod session;
#[cfg(windows)]
pub use session::session_window;

use chrono::{DateTime, TimeDelta, Utc};
use diag_model::{MinidumpSummary, RawEventRecord, SystemSnapshot, WerReportSummary};
use thiserror::Error;

pub use correlation::correlate;
pub use eventlog::{EventXmlError, parse_event_xml};
#[cfg(windows)]
pub use eventlog::{channel_enabled, decode_channel_xml, visit_channel_xml};

/// Inputs from one scan. Keep live dumps distinct until classification so
/// a WATCHDOG file cannot turn a power loss into a blue screen.
#[derive(Debug, Default)]
pub struct Evidence {
    pub events: Vec<RawEventRecord>,
    pub dumps: Vec<MinidumpSummary>,
    pub live_dumps: Vec<MinidumpSummary>,
    pub wer: Vec<WerReportSummary>,
    pub permission_warnings: Vec<String>,
    pub collection_errors: Vec<String>,
}

/// Scan errors that prevent constructing a snapshot. Per-source errors
/// and access denials are part of the returned report instead.
#[derive(Debug, Error)]
pub enum ScanError {
    #[error("InvalidLookbackDays={0}")]
    InvalidLookback(u32),
    #[error("UnsupportedPlatform")]
    UnsupportedPlatform,
}

fn start_time(until: DateTime<Utc>, days: u32) -> Result<DateTime<Utc>, ScanError> {
    TimeDelta::try_days(i64::from(days))
        .filter(|span| *span > TimeDelta::zero())
        .and_then(|span| until.checked_sub_signed(span))
        .ok_or(ScanError::InvalidLookback(days))
}

/// Capture a snapshot ending at the start of this call. No files are written.
pub fn scan(lookback_days: u32, include_raw_xml: bool) -> Result<SystemSnapshot, ScanError> {
    scan_impl(lookback_days, include_raw_xml, false)
}

/// Unified snapshots also include GPU live-kernel reports from the
/// Application channel when ReportArchive has no matching evidence.
pub fn scan_for_snapshot(lookback_days: u32) -> Result<SystemSnapshot, ScanError> {
    scan_impl(lookback_days, false, true)
}

/// Full evidence with source System XML retained for an explicit desktop inspection.
pub fn scan_detailed(lookback_days: u32) -> Result<SystemSnapshot, ScanError> {
    scan_impl(lookback_days, true, true)
}

fn scan_impl(
    lookback_days: u32,
    include_raw_xml: bool,
    application_wer: bool,
) -> Result<SystemSnapshot, ScanError> {
    let until = DateTime::<Utc>::from(std::time::SystemTime::now());
    let since = start_time(until, lookback_days)?;
    #[cfg(windows)]
    {
        use std::{env, path::PathBuf};

        let windows =
            PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()));
        let program_data =
            PathBuf::from(env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into()));
        let mut data = Evidence::default();
        eventlog::collect(lookback_days, include_raw_xml, &mut data);
        data.events
            .retain(|e| (since..=until).contains(&e.timestamp_utc));
        artifacts::collect(&windows, &program_data, since, until, &mut data);
        if application_wer {
            session::supplement_wer(since, until, &mut data);
        }
        Ok(SystemSnapshot::new(
            until,
            lookback_days,
            Some(correlate(data)),
        ))
    }
    #[cfg(not(windows))]
    {
        let _ = (since, include_raw_xml, application_wer);
        Err(ScanError::UnsupportedPlatform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_ranges_cannot_overflow_date_arithmetic() {
        for days in [0, u32::MAX] {
            assert!(start_time(DateTime::UNIX_EPOCH, days).is_err());
        }
        assert_eq!(
            start_time(DateTime::UNIX_EPOCH, 14).unwrap().timestamp(),
            -14 * 86_400
        );
    }
}
