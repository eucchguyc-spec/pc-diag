//! Local, read-only wevtapi transport. No native pointer outlives its call.
mod whea;
use std::marker::PhantomData;
pub use whea::WheaSubscription;

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA, ERROR_NO_MORE_ITEMS,
};
use windows::Win32::System::EventLog::{
    EVT_HANDLE, EvtClose, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection,
    EvtRender, EvtRenderEventXml,
};
use windows::core::{Error, HSTRING, Result};

use super::{parse_event_xml, system_query};
use crate::Evidence;

/// A disabled channel may still have retained historical events. Return its
/// state independently of the query so the caller can report both outcomes.
pub fn channel_enabled(channel: &str) -> Result<bool> {
    use windows::Win32::System::EventLog::{
        EVT_VARIANT, EvtChannelConfigEnabled, EvtGetChannelConfigProperty, EvtOpenChannelConfig,
        EvtVarTypeBoolean,
    };
    let name = HSTRING::from(channel);
    // SAFETY: local session, terminated channel name and reserved flags zero.
    // Adopt the handle immediately so every return below closes it exactly once.
    let config = Handle(
        unsafe { EvtOpenChannelConfig(None, &name, 0)? },
        PhantomData,
    );
    let mut value = EVT_VARIANT::default();
    let mut used = 0;
    let size = size_of::<EVT_VARIANT>() as u32;
    // SAFETY: this property is an inline BOOL in an aligned, writable
    // EVT_VARIANT. The byte count output is separate and the handle is live.
    unsafe {
        EvtGetChannelConfigProperty(
            config.0,
            EvtChannelConfigEnabled,
            0,
            size,
            Some(&mut value),
            &mut used,
        )?
    };
    if used != size || value.Type != EvtVarTypeBoolean.0 as u32 {
        return Err(ERROR_INVALID_DATA.into());
    }
    // SAFETY: both size and scalar discriminant were checked above.
    Ok(unsafe { value.Anonymous.BooleanVal }.as_bool())
}

// The query must be used on the creating thread, even though windows-rs
// represents EVT_HANDLE as a Copy integer. Neither Send nor Sync is valid.
struct Handle(EVT_HANDLE, PhantomData<*mut ()>);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: unique owner of a non-null EvtQuery/EvtNext result. Event
        // handles drop before their query. A destructor cannot retry a close.
        let _ = unsafe { EvtClose(self.0) };
    }
}

fn open_query(channel: &str, selectors: &str) -> Result<Handle> {
    let channel = HSTRING::from(channel);
    let selectors = HSTRING::from(selectors);
    // SAFETY: local session. Both strings are NUL-terminated and live until
    // EvtQuery returns. The binding reports a null handle as an error.
    let raw = unsafe {
        EvtQuery(
            None,
            &channel,
            &selectors,
            EvtQueryChannelPath.0 | EvtQueryReverseDirection.0,
        )?
    };
    Ok(Handle(raw, PhantomData))
}

/// A successful export may contain no matching records or only neighbours
/// after rotation. Check the exact ID in the file that MMC will open.
pub(crate) fn exported_record_exists(path: &HSTRING, exact: &str) -> Result<bool> {
    use windows::Win32::System::EventLog::EvtQueryFilePath;
    let query = HSTRING::from(exact);
    // SAFETY: both local strings are terminated and live throughout EvtQuery.
    let raw = unsafe { EvtQuery(None, path, &query, EvtQueryFilePath.0)? };
    let query = Handle(raw, PhantomData);
    let mut raw = [0isize];
    let mut count = 0;
    // SAFETY: the query remains on the creating thread. The binding uses
    // the one-element slice length and a separate writable return count.
    let result = unsafe { EvtNext(query.0, &mut raw, 5000, 0, &mut count) };
    let event = (raw[0] != 0).then(|| Handle(EVT_HANDLE(raw[0]), PhantomData));
    match result {
        Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => Ok(false),
        Err(e) => Err(e),
        Ok(()) if count == 1 && event.is_some() => Ok(true),
        Ok(()) => Err(ERROR_INVALID_DATA.into()),
    }
}

fn decode_xml(buffer: &[u16], bytes: u32) -> Result<String> {
    if !bytes.is_multiple_of(2) {
        return Err(ERROR_INVALID_DATA.into());
    }
    let text = buffer
        .get(..(bytes / 2) as usize)
        .and_then(|used| used.strip_suffix(&[0]))
        .ok_or(ERROR_INVALID_DATA)?;
    String::from_utf16(text).map_err(|_| ERROR_INVALID_DATA.into())
}

fn render(event: &Handle) -> Result<String> {
    let mut bytes = 0;
    let mut properties = 0;
    // SAFETY: live event handle, null XML context, zero-length sizing
    // probe with two independent writable DWORD outputs.
    let probe = unsafe {
        EvtRender(
            None,
            event.0,
            EvtRenderEventXml.0,
            0,
            None,
            &mut bytes,
            &mut properties,
        )
    };
    match probe {
        Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {}
        Err(e) => return Err(e),
        Ok(()) => return Err(ERROR_INVALID_DATA.into()),
    }

    // Bound a corrupt size before allocating. BufferSize and BufferUsed
    // are byte counts, while the backing storage contains WCHARs.
    if !(2..=16 * 1024 * 1024).contains(&bytes) || !bytes.is_multiple_of(2) {
        return Err(ERROR_INVALID_DATA.into());
    }
    let mut buffer = vec![0u16; (bytes / 2) as usize];
    let mut used = 0;
    // SAFETY: exactly 'bytes' writable, UTF-16 aligned, initialized storage.
    // The event and both output DWORDs remain live and do not alias it.
    unsafe {
        EvtRender(
            None,
            event.0,
            EvtRenderEventXml.0,
            bytes,
            Some(buffer.as_mut_ptr().cast()),
            &mut used,
            &mut properties,
        )?;
    }
    decode_xml(&buffer, used)
}

fn report_error(data: &mut Evidence, operation: &str, error: Error) {
    if error.code() == ERROR_ACCESS_DENIED.to_hresult() {
        if !data.permission_warnings.iter().any(|w| w == "System") {
            data.permission_warnings.push("System".into());
        }
    } else {
        data.collection_errors
            .push(format!("System:{operation}:0x{:08X}", error.code().0));
    }
}

pub(crate) fn collect(lookback_days: u32, include_raw_xml: bool, data: &mut Evidence) {
    let result = visit_channel_xml(
        "System",
        &system_query(lookback_days),
        |event| match event {
            Ok(xml) => match parse_event_xml(&xml, include_raw_xml) {
                Ok(record) => data.events.push(record),
                Err(e) => data.collection_errors.push(format!("System:{e}")),
            },
            Err(e) => report_error(data, "EvtRender", e),
        },
    );
    if let Err((operation, error)) = result {
        report_error(data, operation, error);
    }
}

/// Visit matching local events newest first, retaining only one batch of
/// handles. Individual render failures do not discard the rest of the query.
pub fn visit_channel_xml(
    channel: &str,
    selectors: &str,
    visit: impl FnMut(Result<String>),
) -> std::result::Result<(), (&'static str, Error)> {
    visit_recent(channel, selectors, usize::MAX, visit)
}

/// Restrict the native request itself. Neither XML errors nor short batches
/// permit the caller to read more than the supplied number of records.
pub(crate) fn visit_recent(
    channel: &str,
    selectors: &str,
    mut remaining: usize,
    mut visit: impl FnMut(Result<String>),
) -> std::result::Result<(), (&'static str, Error)> {
    let query = open_query(channel, selectors).map_err(|e| ("EvtQuery", e))?;
    while remaining > 0 {
        let mut raw = [0isize; 16];
        let requested = remaining.min(raw.len());
        let mut count = 0;
        // SAFETY: live query on its creating thread. The binding derives a
        // DWORD element count from this fixed array, separate from 'count'.
        let result = unsafe { EvtNext(query.0, &mut raw[..requested], 10_000, 0, &mut count) };
        match result {
            Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => return Ok(()),
            Err(e) => return Err(("EvtNext", e)),
            Ok(()) => {}
        }
        // Adopt every handle before any fallible work, including validation.
        let batch = raw.map(|r| (r != 0).then(|| Handle(EVT_HANDLE(r), PhantomData)));
        let n = count as usize;
        if n == 0 || n > requested || batch.iter().take(n).any(Option::is_none) {
            return Err(("EvtNext", ERROR_INVALID_DATA.into()));
        }
        remaining -= n;
        for event in batch.iter().take(n).flatten() {
            visit(render(event));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_denied_is_a_single_permission_warning_not_a_scan_failure() {
        let mut data = Evidence::default();
        for op in ["EvtQuery", "EvtNext", "EvtRender"] {
            report_error(&mut data, op, ERROR_ACCESS_DENIED.into());
        }
        assert_eq!(data.permission_warnings, ["System"]);
        assert!(data.collection_errors.is_empty());
        report_error(&mut data, "EvtRender", ERROR_INVALID_DATA.into());
        assert_eq!(data.collection_errors, ["System:EvtRender:0x8007000D"]);
    }

    #[test]
    fn render_uses_only_the_reported_complete_utf16_buffer() {
        assert_eq!(decode_xml(&[0x4e2d, 0, 1], 4).unwrap(), "中");
        for bytes in [0, 2, 3, 6] {
            assert!(decode_xml(&[65, 0], bytes).is_err());
        }
        assert!(decode_xml(&[0xd800, 0], 4).is_err());
    }
}
