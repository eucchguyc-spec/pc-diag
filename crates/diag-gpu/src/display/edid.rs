//! VRR support requires positive evidence from the actual monitor. DXGI's
//! ALLOW_TEARING capability and ordinary EDID vertical ranges do not prove it.
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_Get_Device_Interface_PropertyW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW,
                CM_Open_DevNode_Key, CM_REGISTRY_HARDWARE, CR_SUCCESS, MAX_DEVICE_ID_LEN,
                RegDisposition_OpenExisting,
            },
            Properties::{DEVPKEY_Device_InstanceId, DEVPROP_TYPE_STRING, DEVPROPTYPE},
        },
        Foundation::ERROR_SUCCESS,
        System::Registry::{HKEY, KEY_QUERY_VALUE, RRF_RT_REG_BINARY, RegCloseKey, RegGetValueW},
    },
    core::{HSTRING, PCWSTR, w},
};

pub(super) fn vrr(path: &str) -> Option<bool> {
    // Resolve the opaque monitor device interface to its exact PnP instance.
    // No matching by friendly name, model, serial or ordinal.
    let mut id = [0u16; MAX_DEVICE_ID_LEN as usize];
    let mut len = size_of_val(&id) as u32;
    let mut kind = DEVPROPTYPE::default();
    // SAFETY: the interface string lives through the call. The writable,
    // aligned property buffer is measured in bytes, including space for NUL.
    let status = unsafe {
        CM_Get_Device_Interface_PropertyW(
            &HSTRING::from(path),
            &DEVPKEY_Device_InstanceId,
            &mut kind,
            Some(id.as_mut_ptr().cast()),
            &mut len,
            0,
        )
    };
    if status != CR_SUCCESS || kind != DEVPROP_TYPE_STRING || !len.is_multiple_of(2) {
        return None;
    }
    let id = id.get(..(len / 2) as usize)?;
    let [body @ .., 0] = id else {
        return None;
    };
    if body.is_empty() || body.contains(&0) {
        return None;
    }
    let mut node = 0;
    // SAFETY: id was checked for a single trailing NUL and is still live.
    if unsafe { CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) }
        != CR_SUCCESS
    {
        return None;
    }
    // EDID 1.x permits at most 255 extensions after the base block.
    let mut edid = vec![0u8; 256 * 128];
    let mut len = edid.len() as u32;
    let mut key = HKEY::default();
    // SAFETY: node was located above. OpenExisting with query-only rights
    // cannot create a missing hardware key or modify any values.
    if unsafe {
        CM_Open_DevNode_Key(
            node,
            KEY_QUERY_VALUE.0,
            0,
            RegDisposition_OpenExisting,
            &mut key,
            CM_REGISTRY_HARDWARE,
        )
    } != CR_SUCCESS
    {
        return None;
    }
    // SAFETY: the live key is queried for binary data only. The output
    // buffer is initialized and holds at least len bytes.
    let status = unsafe {
        RegGetValueW(
            key,
            None,
            w!("EDID"),
            RRF_RT_REG_BINARY,
            None,
            Some(edid.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    // SAFETY: this is the sole close of the key returned by the successful open.
    let _ = unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        return None;
    }
    advertisement(edid.get(..len as usize)?)
}

fn advertisement(edid: &[u8]) -> Option<bool> {
    let (blocks, tail) = edid.as_chunks::<128>();
    let (base, extensions) = blocks.split_first()?;
    if !tail.is_empty()
        || !base.starts_with(&[0, 255, 255, 255, 255, 255, 255, 0])
        || base[18] != 1
        || extensions.len() != usize::from(base[126])
        || blocks
            .iter()
            .any(|b| b.iter().copied().fold(0u8, u8::wrapping_add) != 0)
    {
        return None;
    }
    Some(extensions.iter().any(cta_vrr))
}

fn cta_vrr(extension: &[u8; 128]) -> bool {
    // CTA-861 data block collection from byte 4 to the first detailed
    // timing descriptor. Never inspect padding, timings or checksum as data.
    if extension[0] != 0x02 || extension[1] < 3 || !(4..=127).contains(&extension[2]) {
        return false;
    }
    let mut remaining = &extension[4..usize::from(extension[2])];
    let mut found = false;
    while let Some((&header, body)) = remaining.split_first() {
        let Some((payload, rest)) = body.split_at_checked(usize::from(header & 31)) else {
            return false;
        };
        found |= match (header >> 5, payload) {
            // HDMI Forum vendor-specific data block (OUI C4-5D-D8) or
            // HDMI Forum Sink Capability Data Block (extended tag 0x79).
            (3, [0xd8, 0x5d, 0xc4, scds @ ..]) | (7, [0x79, 0, 0, scds @ ..]) => {
                if let [1, _, _, _, _, range, low, ..] = scds {
                    let min = range & 0x3f;
                    let max = (u16::from(range & 0xc0) << 2) | u16::from(*low);
                    // In HDMI Forum VRR, zero selects the mode's upper
                    // limit. The minimum must still be present and valid.
                    (1..=48).contains(&min) && (max == 0 || max >= 100)
                } else {
                    false
                }
            }
            // AMD VSDB (OUI 00-00-1A) FreeSync capability and range.
            (3, [0x1a, 0, 0, version @ 1..=3, caps, min, max, _, ..]) => {
                let upper = match *version {
                    1 => u16::from(*max),
                    2 if payload.len() >= 13 => u16::from(*max),
                    3 if payload.len() >= 15 => {
                        u16::from(payload[13]) | (u16::from(payload[14] & 3) << 8)
                    }
                    _ => 0,
                };
                caps & 1 != 0 && *min > 0 && upper > u16::from(*min)
            }
            _ => false,
        };
        remaining = rest;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn advertises_vrr(edid: &[u8]) -> bool {
        advertisement(edid) == Some(true)
    }

    #[test]
    fn no_declaration_is_distinct_from_an_unreadable_edid() {
        let bytes = edid(&[]);
        assert_eq!(advertisement(&bytes), Some(false));
        assert_eq!(advertisement(&bytes[..128]), None);
    }

    fn edid(payload: &[u8]) -> Vec<u8> {
        let mut data = vec![0u8; 256];
        data[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        data[18] = 1;
        data[19] = 4;
        data[126] = 1;
        data[128..131].copy_from_slice(&[2, 3, 4 + payload.len() as u8]);
        data[132..132 + payload.len()].copy_from_slice(payload);
        for block in data.as_chunks_mut::<128>().0 {
            block[127] = block.iter().copied().fold(0u8, u8::wrapping_sub);
        }
        data
    }

    #[test]
    fn hdmi_vrr_upper_limit_can_come_from_the_video_mode() {
        for (min, max, expected) in [
            (40, 0, true),
            (40, 99, false),
            (40, 100, true),
            (0, 0, false),
        ] {
            let bytes = edid(&[0x6a, 0xd8, 0x5d, 0xc4, 1, 0, 0, 0, 0, min, max]);
            assert_eq!(advertisement(&bytes), Some(expected));
        }
    }

    #[test]
    fn vrr_requires_a_recognized_range_and_capability() {
        for block in [
            vec![0x6a, 0xd8, 0x5d, 0xc4, 1, 0, 0, 0, 0, 40, 120],
            vec![0xea, 0x79, 0, 0, 1, 0, 0, 0, 0, 48, 144],
            vec![0x68, 0x1a, 0, 0, 1, 1, 48, 165, 0],
            vec![0x6d, 0x1a, 0, 0, 2, 1, 48, 165, 0, 0, 0, 0, 0, 0],
            vec![0x6f, 0x1a, 0, 0, 3, 1, 48, 0, 0, 0, 0, 0, 0, 0, 24, 1],
        ] {
            assert!(advertises_vrr(&edid(&block)));
        }
        for block in [
            vec![],
            vec![0x6a, 0xd8, 0x5d, 0xc4, 1, 0, 0, 0, 0, 0, 120],
            vec![0x68, 0x1a, 0, 0, 1, 0, 48, 165, 0],
            vec![0x68, 0x1a, 0, 0, 3, 1, 48, 165, 0],
            vec![0x6f, 0x1a, 0, 0, 3, 1, 48, 165, 0, 0, 0, 0, 0, 0, 24, 0],
            vec![0x68, 0x1a, 0, 0, 1, 1, 60, 60, 0],
            vec![0x68, 0, 0, 0, 1, 1, 48, 165, 0],
        ] {
            assert!(!advertises_vrr(&edid(&block)));
        }
    }

    #[test]
    fn invalid_lengths_and_corrupted_checksums_never_prove_vrr() {
        let mut data = edid(&[0x68, 0x1a, 0, 0, 1, 1, 48, 165, 0]);
        for len in 0..data.len() {
            assert!(!advertises_vrr(&data[..len]));
        }
        data[255] ^= 1;
        assert!(!advertises_vrr(&data));
        assert!(!advertises_vrr(&edid(&[
            0x7f, 0x1a, 0, 0, 1, 1, 48, 165, 0
        ])));
        assert!(!advertises_vrr(&edid(&[
            0x68, 0x1a, 0, 0, 1, 1, 48, 165, 0, 0x61
        ])));
    }
}
