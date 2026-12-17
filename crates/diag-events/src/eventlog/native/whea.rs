//! Pull subscription for the processor check. It starts at the test timestamp
//! (including the gap between creating the test and opening the subscription).
//! No polling callback crosses the ABI and no previous log is scanned per tick.
use super::{Handle, render};
use chrono::{DateTime, SecondsFormat, Utc};
use std::{io, marker::PhantomData};
use windows::{
    Win32::{
        Foundation::{ERROR_NO_MORE_ITEMS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{
            EventLog::{
                EVT_HANDLE, EvtNext, EvtSubscribe, EvtSubscribeStartAtOldestRecord,
                EvtSubscribeStrict,
            },
            Threading::{CreateEventW, ResetEvent, WaitForSingleObject},
        },
    },
    core::{HSTRING, Owned, PCWSTR, w},
};

/// Must stay on its owning thread. Drop closes the subscription before the
/// kernel event it signals, in the declaration order below.
pub struct WheaSubscription {
    subscription: Handle,
    signal: Owned<HANDLE>,
}

fn selector(start: DateTime<Utc>) -> String {
    // XPath against a single channel, not a QueryList. Round the lower bound
    // down to milliseconds and recheck the original UTC time in the consumer.
    let utc = start.to_rfc3339_opts(SecondsFormat::Millis, true);
    format!(
        "*[System[Provider[@Name='Microsoft-Windows-WHEA-Logger'] and (EventID=19 or EventID=18) and TimeCreated[@SystemTime >= '{utc}']]]"
    )
}

fn failure(operation: &str, error: windows::core::Error) -> io::Error {
    io::Error::other(format!("WHEA:{operation}:0x{:08X}", error.code().0))
}

impl WheaSubscription {
    pub fn new(start: DateTime<Utc>) -> io::Result<Self> {
        if !super::channel_enabled("System").map_err(|e| failure("Channel", e))? {
            return Err(io::Error::other("WHEA:SystemChannelDisabled"));
        }
        // SAFETY: manual-reset event, no custom ACL, no name. Its owner outlives
        // the only subscription using this handle.
        let event = unsafe { CreateEventW(None, true, true, PCWSTR::null()) }
            .map_err(|e| failure("CreateEvent", e))?;
        // SAFETY: sole owner of the returned kernel handle.
        let signal = unsafe { Owned::new(event) };
        let query = HSTRING::from(selector(start));
        // SAFETY: local session; fixed channel and NUL-terminated selector are
        // live for the call. Pull mode uses no callback or context pointer.
        let raw = unsafe {
            EvtSubscribe(
                None,
                Some(*signal),
                w!("System"),
                &query,
                None,
                None,
                None,
                EvtSubscribeStartAtOldestRecord.0 | EvtSubscribeStrict.0,
            )
        }
        .map_err(|e| failure("Subscribe", e))?;
        Ok(Self {
            subscription: Handle(raw, PhantomData),
            signal,
        })
    }

    /// Drain up to 256 events on signal. EvtNext maintains the cursor.
    /// Report stale subscriptions and malformed records instead of treating
    /// either as a successful empty interval.
    pub fn drain(&mut self, mut visit: impl FnMut(&str) -> io::Result<()>) -> io::Result<()> {
        // Follow the documented pull subscription protocol. Calling EvtNext
        // repeatedly with timeout zero can leave the first RPC outstanding
        // and make the next poll fail with ERROR_INVALID_OPERATION.
        // SAFETY: live manual-reset event and a zero-duration probe.
        match unsafe { WaitForSingleObject(*self.signal, 0) } {
            WAIT_OBJECT_0 => {}
            WAIT_TIMEOUT => return Ok(()),
            _ => return Err(io::Error::last_os_error()),
        }
        for _ in 0..32 {
            let mut raw = [0isize; 8];
            let mut count = 0;
            // SAFETY: live subscription, initialized handle array and separate
            // output count. A timed-out event RPC is a failed monitor, never
            // proof that no hardware errors were reported.
            let result = unsafe { EvtNext(self.subscription.0, &mut raw, 200, 0, &mut count) };
            let batch = raw.map(|h| (h != 0).then(|| Handle(EVT_HANDLE(h), PhantomData)));
            match result {
                Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => {
                    // SAFETY: reset the owned manual-reset event only after draining.
                    unsafe { ResetEvent(*self.signal) }.map_err(|e| failure("ResetEvent", e))?;
                    return Ok(());
                }
                Err(e) => return Err(failure("Next", e)),
                Ok(()) => {}
            }
            let valid = batch
                .get(..count as usize)
                .filter(|v| !v.is_empty())
                .ok_or(io::ErrorKind::InvalidData)?;
            for handle in valid {
                let event = handle.as_ref().ok_or(io::ErrorKind::InvalidData)?;
                let xml = render(event).map_err(|e| failure("Render", e))?;
                visit(&xml)?;
            }
        }
        Ok(())
    }
}

#[test]
fn start_filter_keeps_both_processor_events_and_submillisecond_boundaries() {
    let start = DateTime::parse_from_rfc3339("2026-09-09T04:05:06.1234567+08:00")
        .unwrap()
        .to_utc();
    let xpath = selector(start);
    assert!(xpath.contains("@SystemTime >= '2026-09-08T20:05:06.123Z'"));
    assert!(xpath.contains("Microsoft-Windows-WHEA-Logger"));
    assert!(xpath.contains("(EventID=19 or EventID=18)"));
    assert!(!xpath.contains("EventID=17"));
}
