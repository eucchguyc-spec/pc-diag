//! Bound every variable-length result. CM device lists use UTF-16 code units,
//! while DEVPKEY and registry queries use byte counts.
use super::{CmResult, check};
use chrono::{DateTime, Datelike, Utc};
use std::collections::HashMap;
use windows::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::*},
        Foundation::{DEVPROPKEY, ERROR_MORE_DATA, ERROR_SUCCESS},
        System::Registry::{
            HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

const ATTEMPTS: usize = 5;
const MAX_BYTES: usize = 65536;

/// Re-query the size on every retry. A concurrent hot-plug may shrink or
/// grow the MULTI_SZ; never parse an incomplete buffer.
pub(super) fn wide_list(
    mut measure: impl FnMut(&mut u32) -> CONFIGRET,
    mut fill: impl FnMut(&mut [u16]) -> CONFIGRET,
    max_units: u32,
) -> CmResult<Vec<u16>> {
    for _ in 0..ATTEMPTS {
        let mut count = 0;
        match measure(&mut count) {
            CR_BUFFER_SMALL => continue,
            c => check(c)?,
        }
        if !(1..=max_units).contains(&count) {
            return Err(CR_INVALID_DATA);
        }
        let mut buf = vec![0u16; count as usize];
        match fill(&mut buf) {
            CR_BUFFER_SMALL => continue,
            c => check(c)?,
        }
        if buf[0] != 0 && !buf.windows(2).any(|w| w == [0, 0]) {
            return Err(CR_INVALID_DATA);
        }
        return Ok(buf);
    }
    Err(CR_BUFFER_SMALL)
}

pub(super) fn present_ids() -> CmResult<Vec<u16>> {
    wide_list(
        // SAFETY: a null filter requests all present IDs; one valid DWORD output.
        |n| unsafe { CM_Get_Device_ID_List_SizeW(n, PCWSTR::null(), CM_GETIDLIST_FILTER_PRESENT) },
        // SAFETY: windows-rs derives capacity from the live UTF-16 slice.
        |b| unsafe { CM_Get_Device_ID_ListW(PCWSTR::null(), b, CM_GETIDLIST_FILTER_PRESENT) },
        16_777_216,
    )
}

fn value(
    expected: DEVPROPTYPE,
    mut query: impl FnMut(&mut DEVPROPTYPE, &mut [u8], &mut u32) -> CONFIGRET,
) -> CmResult<Vec<u8>> {
    let mut buf = vec![0u8; 256];
    for _ in 0..ATTEMPTS {
        let mut kind = DEVPROPTYPE::default();
        let mut used = buf.len() as u32;
        match query(&mut kind, &mut buf, &mut used) {
            CR_BUFFER_SMALL => {
                if used as usize <= buf.len() || used as usize > MAX_BYTES {
                    return Err(CR_INVALID_DATA);
                }
                buf.resize(used as usize, 0);
            }
            CR_SUCCESS => {
                if used as usize > buf.len() || used == 0 || kind != expected {
                    return Err(CR_INVALID_DATA);
                }
                buf.truncate(used as usize);
                return Ok(buf);
            }
            other => return Err(other),
        }
    }
    Err(CR_BUFFER_SMALL)
}

fn property(node: u32, key: DEVPROPKEY, expected: DEVPROPTYPE) -> CmResult<Vec<u8>> {
    value(expected, |kind, b, len| {
        // SAFETY: each buffer is writable for len bytes, the key is the SDK
        // value, and the two scalar output fields do not overlap it.
        unsafe { CM_Get_DevNode_PropertyW(node, &key, kind, Some(b.as_mut_ptr()), len, 0) }
    })
}

fn wide_text(words: &[u16]) -> Option<String> {
    let end = words.iter().position(|x| *x == 0)?;
    if words[end..].iter().any(|&n| n != 0) {
        return None;
    }
    let s = String::from_utf16(&words[..end]).ok()?;
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(super) fn text(bytes: &[u8]) -> Option<String> {
    let (pairs, extra) = bytes.as_chunks::<2>();
    if !extra.is_empty() {
        return None;
    }
    let units = pairs
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect::<Vec<_>>();
    wide_text(&units)
}

pub(crate) fn string(node: u32, key: DEVPROPKEY) -> Option<String> {
    text(&property(node, key, DEVPROP_TYPE_STRING).ok()?)
}
pub(crate) fn dword(node: u32, key: DEVPROPKEY) -> Option<u32> {
    let bytes = property(node, key, DEVPROP_TYPE_UINT32).ok()?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

pub(crate) fn is_present(node: u32) -> Option<bool> {
    let bytes = property(node, DEVPKEY_Device_IsPresent, DEVPROP_TYPE_BOOLEAN).ok()?;
    match bytes.as_slice() {
        [v] => Some(*v != 0),
        _ => None,
    }
}

pub(super) fn container(node: u32) -> Option<[u8; 16]> {
    let bytes = property(node, DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID).ok()?;
    let id: [u8; 16] = bytes.try_into().ok()?;
    // The machine-wide base container cannot prove two nodes are one hub.
    (id != [0; 16] && id != [0xff; 16] && !(id[..8] == [0; 8] && id[8..] == [0xff; 8]))
        .then_some(id)
}

fn filetime(bytes: &[u8]) -> Option<String> {
    let ticks = u64::from_le_bytes(bytes.try_into().ok()?);
    let epoch = (ticks / 10_000_000) as i64 - 11_644_473_600;
    let date = DateTime::<Utc>::from_timestamp(epoch, 0)?;
    (1602..=9999)
        .contains(&date.year())
        .then(|| date.format("%Y-%m-%d").to_string())
}

pub(crate) fn driver_date(node: u32) -> Option<String> {
    filetime(&property(node, DEVPKEY_Device_DriverDate, DEVPROP_TYPE_FILETIME).ok()?)
}

pub(super) fn signature(node: u32, inf: Option<&str>) -> Option<bool> {
    // DEVPKEY_Device_DriverRank is 0xSSGGTHHH. Only the top signature
    // score of an installed INF is positive evidence. Other scores can
    // represent unknown state. This is not a revalidation of a live .sys.
    // https://learn.microsoft.com/windows-hardware/drivers/install/signature-score--windows-vista-and-later-
    inf?;
    let rank = dword(node, DEVPKEY_Device_DriverRank)?;
    (rank >> 24 == 0).then_some(true)
}

fn service_key(name: &str) -> Option<HSTRING> {
    if name.trim() != name
        || name.is_empty()
        || name.encode_utf16().count() > 256
        || matches!(name, "." | "..")
        || name.contains(['\\', '/'])
        || name.chars().any(char::is_control)
    {
        return None;
    }
    Some(HSTRING::from(format!(
        r"SYSTEM\CurrentControlSet\Services\{name}"
    )))
}

fn binary(raw: &str) -> Option<String> {
    // Service arguments may contain private data. Retain only the image
    // path as reported. Do not expand environment variables or execute it.
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(char::is_control) {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    for (i, _) in lower.match_indices('.') {
        let Some(suffix) = lower.get(i..i + 4) else {
            continue;
        };
        if !matches!(suffix, ".sys" | ".exe" | ".dll") {
            continue;
        }
        let tail = &raw[i + 4..];
        let path = if let Some(quoted) = raw.strip_prefix('"') {
            if !tail.starts_with('"') {
                continue;
            }
            quoted.get(..i + 3)?
        } else {
            if !tail.is_empty() && !tail.starts_with(' ') {
                continue;
            }
            &raw[..i + 4]
        };
        if !path.contains('"') {
            return Some(path.to_owned());
        }
    }
    None
}

fn image(name: &str) -> Option<String> {
    let path = service_key(name)?;
    let mut buf = vec![0u16; 260];
    for _ in 0..ATTEMPTS {
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: key and value are terminated, the writable aligned buffer
        // has exactly the advertised byte capacity. No expansion or writes.
        let result = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &path,
                w!("ImagePath"),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if !bytes.is_multiple_of(2) || bytes as usize > MAX_BYTES {
            return None;
        }
        let units = bytes as usize / 2;
        match result {
            ERROR_MORE_DATA if units > buf.len() => buf.resize(units, 0),
            ERROR_SUCCESS => return binary(&wide_text(buf.get(..units)?)?),
            _ => return None,
        }
    }
    None
}

#[derive(Default)]
pub(super) struct Services(HashMap<String, Option<String>>);
impl Services {
    pub fn lookup(&mut self, name: &str) -> Option<String> {
        self.0
            .entry(name.to_ascii_lowercase())
            .or_insert_with(|| image(name))
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn growing_list_rereads_size_and_retries_are_bounded() {
        let mut n = 0;
        let ids = wide_list(
            |size| {
                n += 1;
                *size = if n == 1 { 2 } else { 5 };
                CR_SUCCESS
            },
            |b| {
                if b.len() == 2 {
                    return CR_BUFFER_SMALL;
                }
                b.copy_from_slice(&[65, 0, 66, 0, 0]);
                CR_SUCCESS
            },
            10,
        )
        .unwrap();
        assert_eq!(ids, [65, 0, 66, 0, 0]);
        assert_eq!(n, 2);
        let mut calls = 0;
        assert_eq!(
            wide_list(
                |n| {
                    *n = 100;
                    CR_SUCCESS
                },
                |_| {
                    calls += 1;
                    CR_BUFFER_SMALL
                },
                100
            ),
            Err(CR_BUFFER_SMALL)
        );
        assert_eq!(calls, ATTEMPTS);
        assert_eq!(
            wide_list(
                |n| {
                    *n = 0;
                    CR_SUCCESS
                },
                |_| panic!(),
                100
            ),
            Err(CR_INVALID_DATA)
        );
        assert_eq!(
            wide_list(
                |n| {
                    *n = 2;
                    CR_SUCCESS
                },
                |b| {
                    b.fill(1);
                    CR_SUCCESS
                },
                100
            ),
            Err(CR_INVALID_DATA)
        );
    }
    #[test]
    fn variable_properties_validate_size_type_and_utf16() {
        let result = value(DEVPROP_TYPE_STRING, |ty, b, n| {
            if b.len() < 512 {
                *n = 512;
                return CR_BUFFER_SMALL;
            }
            *ty = DEVPROP_TYPE_STRING;
            *n = 4;
            b[0] = 65;
            CR_SUCCESS
        })
        .unwrap();
        assert_eq!(text(&result).as_deref(), Some("A"));
        assert_eq!(
            value(DEVPROP_TYPE_STRING, |_, _, _| CR_SUCCESS),
            Err(CR_INVALID_DATA)
        );
        assert_eq!(
            value(DEVPROP_TYPE_STRING, |_, _, n| {
                *n = u32::MAX;
                CR_BUFFER_SMALL
            }),
            Err(CR_INVALID_DATA)
        );
        for raw in [
            &[1, 2, 3][..],
            &[65, 0],
            &[0, 216, 0, 0],
            &[65, 0, 0, 0, 66, 0],
        ] {
            assert_eq!(text(raw), None);
        }
    }
    #[test]
    fn service_key_and_path_are_data_only() {
        for key in ["", r"..\Other", "hello/else", "BOOT\0evil"] {
            assert!(service_key(key).is_none())
        }
        let plain = r"\SystemRoot\System32\drivers\USBXHCI.SYS";
        assert_eq!(binary(plain).as_deref(), Some(plain));
        assert_eq!(
            binary(r#""C:\OEM drivers\my.sys" /extra "#).as_deref(),
            Some(r"C:\OEM drivers\my.sys")
        );
        assert_eq!(
            binary(r"%SystemRoot%\System32\svchost.exe -k USB").as_deref(),
            Some(r"%SystemRoot%\System32\svchost.exe")
        );
        assert_eq!(binary("driver.sysx"), None);
        assert_eq!(binary("driver.sys\nbad"), None);
    }
    #[test]
    fn driver_date_is_utc_not_the_local_time_zone() {
        let ticks = (1_718_409_600u64 + 11_644_473_600) * 10_000_000;
        assert_eq!(
            filetime(&ticks.to_le_bytes()).as_deref(),
            Some("2024-06-15")
        );
        assert_eq!(filetime(&[0; 8]), None);
        assert_eq!(filetime(&[0; 4]), None);
    }
}
