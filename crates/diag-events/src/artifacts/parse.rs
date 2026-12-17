use chrono::{DateTime, Datelike, Utc};
use diag_model::WerReportSummary;

// Windows crash evidence cannot predate the Unix epoch. Four-digit RFC 3339
// years also exclude uninitialized fill bytes such as PAGEPAGE and all ones
// that chrono would otherwise interpret as dates thousands of years ahead.
pub(super) fn usable_time(time: &DateTime<Utc>) -> bool {
    (1970..=9999).contains(&time.year())
}

// FILETIME stores 100 ns ticks from 1601-01-01 UTC.
fn filetime(ticks: u64) -> Option<DateTime<Utc>> {
    let seconds = i64::try_from(ticks / 10_000_000).ok()? - 11_644_473_600;
    let nanos = u32::try_from(ticks % 10_000_000).ok()? * 100;
    DateTime::from_timestamp(seconds, nanos).filter(usable_time)
}

#[derive(Debug, Default)]
pub(super) struct DumpHeader {
    pub code: Option<u32>,
    pub params: [u64; 4],
    pub time: Option<DateTime<Utc>>,
}

// x64 Windows Kits 10.0.26100.0/um/mindumpdef.h, DUMP_HEADER64.
// https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/System/Diagnostics/Debug/struct.DUMP_HEADER64.html
const SYSTEM_TIME: usize = 0xfa8;
pub(super) const DUMP_READ_LIMIT: u64 = (SYSTEM_TIME + 8) as u64;

fn word<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], &'static str> {
    bytes
        .get(offset..)
        .and_then(|tail| tail.first_chunk())
        .copied()
        .ok_or("TruncatedDumpHeader")
}

pub(super) fn dump(bytes: &[u8]) -> Result<DumpHeader, &'static str> {
    if word::<8>(bytes, 0)? != *b"PAGEDU64" {
        return Err("InvalidDumpSignature");
    }
    let code = u32::from_le_bytes(word(bytes, 0x38)?);
    // Four bytes of padding separate the ULONG code and aligned ULONG64 parameters.
    let mut params = [0; 4];
    for (index, param) in params.iter_mut().enumerate() {
        *param = u64::from_le_bytes(word(bytes, 0x40 + 8 * index)?);
    }
    // A partial header may still contain the entire bug check record.
    let time = word(bytes, SYSTEM_TIME)
        .ok()
        .map(u64::from_le_bytes)
        .and_then(filetime);
    Ok(DumpHeader {
        code: Some(code),
        params,
        time,
    })
}

pub(super) fn watchdog_code(name: &str) -> Option<u32> {
    // Do not match substrings in WATCHDOG-YYYYMMDD-HHMM.dmp.
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .find_map(|part| {
            let digits = part
                .strip_prefix("0x")
                .or_else(|| part.strip_prefix("0X"))
                .or_else(|| (part.len() == 8).then_some(part))
                .map(|hex| hex.trim_start_matches('0'))
                .unwrap_or(part);
            match digits {
                "141" => Some(0x141),
                "117" => Some(0x117),
                "193" => Some(0x193),
                _ => None,
            }
        })
}

fn decode(bytes: &[u8]) -> Result<String, &'static str> {
    if let Some(body) = bytes.strip_prefix(b"\xff\xfe") {
        let (pairs, rest) = body.as_chunks::<2>();
        if !rest.is_empty() {
            return Err("InvalidUtf16Le");
        }
        char::decode_utf16(pairs.iter().copied().map(u16::from_le_bytes))
            .collect::<Result<String, _>>()
            .map_err(|_| "InvalidUtf16Le")
    } else {
        let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        std::str::from_utf8(body)
            .map(str::to_owned)
            .map_err(|_| "InvalidUtf8")
    }
}

fn signature_index(key: &str) -> Option<u32> {
    let suffix = key.strip_prefix("sig[")?;
    let index = suffix
        .strip_suffix("].value")
        .or_else(|| suffix.strip_suffix(']'))?;
    if !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    index.parse().ok()
}

pub(super) fn wer(
    bytes: &[u8],
    archive_name: String,
    modified: impl FnOnce() -> Option<DateTime<Utc>>,
) -> Result<WerReportSummary, &'static str> {
    let text = decode(bytes)?;
    let text = text.trim_end_matches('\0');
    if text.contains('\0') {
        return Err("EmbeddedNul");
    }
    let mut event_type = None;
    let mut time = None;
    let mut code = None;
    let mut params = std::collections::BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "eventtype" if !value.is_empty() => event_type = Some(value.to_owned()),
            "eventtime" => {
                time = value
                    .parse()
                    .ok()
                    .and_then(filetime)
                    .or_else(|| value.parse().ok().filter(usable_time))
                    .or(time);
            }
            // WER's .Name strings can be localized. Only the indices are stable.
            key => match signature_index(key) {
                Some(0) if !value.is_empty() => code = Some(value.to_owned()),
                Some(index) if index > 0 => {
                    params.insert(format!("P{index}"), value.to_owned());
                }
                _ => {}
            },
        }
    }
    Ok(WerReportSummary {
        archive_name,
        file_path: None,
        channel: None,
        event_record_id: None,
        event_type: event_type.ok_or("MissingEventType")?,
        timestamp_utc: time.or_else(modified).ok_or("MissingEventTime")?,
        code,
        params,
    })
}
