//! Optional read-only NVAPI thermal channels. The public NVML sensor is
//! preferred. The V2 channel ABI used by LACT is not a public NVIDIA contract.
//! Require both driver-supplied channel type and primary index, never assume
//! the hottest channel is the second entry on a particular GPU family.
//! https://github.com/ilya-zlobintsev/LACT/blob/master/lact-daemon/src/server/gpu_controller/nvidia/nvapi.rs
use super::Session;
use diag_model::{GpuAdapterReport, GpuTelemetry, GpuTelemetryProvider, HotspotProbe};
use std::{ffi::c_void, mem::transmute, ptr};
use windows::Win32::Foundation::LUID;

type Gpu = *mut c_void;
type Enumerate = unsafe extern "C" fn(*mut Gpu, *mut u32) -> i32;
type GetLuid = unsafe extern "C" fn(Gpu, *mut LUID) -> i32;
type GetInfo = unsafe extern "C" fn(Gpu, *mut ChannelInfo) -> i32;
type GetSample = unsafe extern "C" fn(Gpu, *mut ChannelSample) -> i32;
const ENUM_PHYSICAL_GPUS: u32 = 0xe5ac_921f;
const GET_ADAPTER_ID: u32 = 0x0ff0_7fde;
const CHANNEL_INFO: u32 = 0x0bc8_163d;
const CHANNEL_STATUS: u32 = 0x65fe_3aad;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Channel {
    class: u32,
    kind: u32,
    metadata: [u32; 19],
}

#[repr(C)]
struct ChannelInfo {
    version: u32,
    mask: u32,
    reserved: [u8; 32],
    channels: [Channel; 32],
    primary: [u8; 5],
    padding: [u8; 3],
}

#[repr(C)]
struct ChannelSample {
    version: u32,
    mask: u32,
    reserved: [u8; 32],
    readings: [i32; 32],
}

const INFO_V2: u32 = 0x0002_0ab0;
const SAMPLE_V2: u32 = 0x0002_00a8;
const _: () = {
    assert!(size_of::<ChannelInfo>() == 2736);
    assert!(std::mem::offset_of!(ChannelInfo, primary) == 2728);
    assert!(size_of::<ChannelSample>() == 168);
    assert!(std::mem::offset_of!(ChannelSample, readings) == 40);
};

impl ChannelInfo {
    fn new() -> Self {
        Self {
            version: INFO_V2,
            mask: 0,
            reserved: [0; 32],
            channels: [Channel::default(); 32],
            primary: [u8::MAX; 5],
            padding: [0; 3],
        }
    }

    fn index(&self, kind: u8) -> Option<u8> {
        let &i = self.primary.get(usize::from(kind))?;
        let channel = self.channels.get(usize::from(i))?;
        (self.version == INFO_V2 && self.mask & (1u32 << i) != 0 && channel.kind == u32::from(kind))
            .then_some(i)
    }
}

fn read_pair(
    probe: &mut HotspotProbe,
    info: impl FnOnce(&mut ChannelInfo) -> i32,
    sample: impl FnOnce(&mut ChannelSample) -> i32,
) -> Result<(), &'static str> {
    let mut meta = ChannelInfo::new();
    let status = info(&mut meta);
    probe.nvapi_info_status = Some(status);
    if status != 0 {
        return Err("ChannelInfoFailed");
    }
    let core = meta.index(0).ok_or("CoreChannelUnavailable")?;
    let hot = meta.index(1).ok_or("HotspotChannelUnavailable")?;
    probe.core_channel = Some(core);
    probe.hotspot_channel = Some(hot);
    let mask = (1u32 << core) | (1u32 << hot);
    let mut data = ChannelSample {
        version: SAMPLE_V2,
        mask,
        reserved: [0; 32],
        readings: [0; 32],
    };
    let status = sample(&mut data);
    probe.nvapi_sample_status = Some(status);
    if status != 0 {
        return Err("SampleFailed");
    }
    if data.version != SAMPLE_V2 || data.mask & mask != mask {
        return Err("InvalidPacket");
    }
    // Both indices were checked against a 32-entry metadata array above.
    let (a, b) = (
        data.readings[usize::from(core)],
        data.readings[usize::from(hot)],
    );
    if a <= 0 || b < a || b >= 255 * 256 {
        return Err("InvalidSample");
    }
    probe.core_q8 = Some(a);
    probe.hotspot_q8 = Some(b);
    Ok(())
}

// Never use enumeration order or a GPU model name as identity. A linked
// adapter can correspond to multiple physical GPUs, in which case skip it.
fn unique<T: Copy>(items: &[(String, T)], id: &str) -> Option<T> {
    let mut matched = items.iter().filter(|(key, _)| key.eq_ignore_ascii_case(id));
    let first = matched.next()?.1;
    matched.next().is_none().then_some(first)
}

fn read(api: &Session, id: &str, probe: &mut HotspotProbe) -> Result<(), &'static str> {
    // SAFETY: these are NVAPI's C entry points for physical GPU enumeration
    // and OS adapter identity, plus the two private, fixed V2 channel calls.
    // Missing symbols are null. All pointers stay within the session borrow.
    let (enumerate, luid, info, sample) = unsafe {
        (
            transmute::<*mut c_void, Option<Enumerate>>(api.resolve(ENUM_PHYSICAL_GPUS)),
            transmute::<*mut c_void, Option<GetLuid>>(api.resolve(GET_ADAPTER_ID)),
            transmute::<*mut c_void, Option<GetInfo>>(api.resolve(CHANNEL_INFO)),
            transmute::<*mut c_void, Option<GetSample>>(api.resolve(CHANNEL_STATUS)),
        )
    };
    let (Some(enumerate), Some(luid), Some(info), Some(sample)) = (enumerate, luid, info, sample)
    else {
        return Err("EntryPointUnavailable");
    };
    let mut handles = [ptr::null_mut(); 64]; // NVAPI_MAX_PHYSICAL_GPUS
    let mut count = 0;
    // SAFETY: the writable array and count have the full SDK capacity.
    if unsafe { enumerate(handles.as_mut_ptr(), &mut count) } != 0 || count as usize > handles.len()
    {
        return Err("EnumerationFailed");
    }
    let mut identities = Vec::new();
    for &h in &handles[..count as usize] {
        let mut key = LUID::default();
        // SAFETY: h came from this live session. The output is an aligned LUID.
        if h.is_null() || unsafe { luid(h, &mut key) } != 0 {
            return Err("IdentityUnavailable");
        }
        identities.push((crate::luid(key), h));
    }
    let h = unique(&identities, id).ok_or("NoUniqueAdapter")?;
    // SAFETY: this uniquely matched handle is valid within the session.
    // Each initialized V2 packet has the exact size encoded in its version.
    unsafe { read_pair(probe, |packet| info(h, packet), |packet| sample(h, packet)) }
}

fn needs_fallback(t: &GpuTelemetry) -> bool {
    t.provider == GpuTelemetryProvider::Nvml
        && t.core_temp_c.is_some()
        && t.hotspot_temp_c.is_none()
        && t.hotspot_probe.as_ref().is_some_and(|p| {
            // Missing API, INVALID_ARGUMENT (pre-v615 sensor enum), or
            // NOT_SUPPORTED only. Do not retry permission or device errors.
            [p.nvml_v_status, p.nvml_legacy_status]
                .into_iter()
                .all(|s| matches!(s, None | Some(2 | 3)))
        })
}

pub(super) fn enrich(api: Option<&Session>, adapters: &mut [GpuAdapterReport]) {
    for g in adapters {
        if g.vendor_id != 0x10de || g.is_software {
            continue;
        }
        let Some(t) = g.telemetry.as_mut().filter(|t| needs_fallback(t)) else {
            continue;
        };
        let Some(probe) = t.hotspot_probe.as_mut() else {
            continue;
        };
        match api
            .ok_or("NvapiUnavailable")
            .and_then(|session| read(session, &g.luid, probe))
        {
            Ok(()) => {
                t.hotspot_source = Some("NvapiThermalChannels".to_owned());
                probe.nvapi_result = Some("Success".to_owned());
            }
            Err(reason) => probe.nvapi_result = Some(reason.to_owned()),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(m: &mut ChannelInfo) -> i32 {
        assert_eq!(m.version, INFO_V2);
        m.mask = 0x7f;
        m.primary = [0, 1, 255, 255, 255];
        m.channels[1].kind = 1;
        0
    }

    #[test]
    fn observed_ada_pair_is_signed_fixed_point() {
        let mut p = HotspotProbe::default();
        let result = read_pair(&mut p, metadata, |s| {
            assert_eq!((s.version, s.mask), (SAMPLE_V2, 3));
            s.readings[0] = 11382;
            s.readings[1] = 13728;
            0
        });
        assert_eq!(result, Ok(()));
        assert_eq!(p.paired_celsius(), Some((11382.0 / 256.0, 13728.0 / 256.0)));
        assert_eq!(p.hotspot_q8, Some(13728));
        assert_eq!(p.nvapi_sample_status, Some(0));
    }

    #[test]
    fn driver_selects_channels_instead_of_assuming_fixed_indices() {
        let mut p = HotspotProbe::default();
        let result = read_pair(
            &mut p,
            |m| {
                m.primary[0] = 4;
                m.primary[1] = 31;
                m.channels[31].kind = 1;
                m.mask = 0x8000_0010;
                0
            },
            |s| {
                assert_eq!(s.mask, 0x8000_0010);
                s.readings[4] = 50 * 256;
                s.readings[31] = 71 * 256;
                0
            },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(p.paired_celsius(), Some((50.0, 71.0)));
        assert_eq!(p.hotspot_channel, Some(31));
    }

    #[test]
    fn missing_invalid_or_conflicting_channels_never_trigger_a_sample() {
        for (i, kind, mask, rc) in [
            (255, 1, 3, 0),
            (32, 1, 3, 0),
            (1, 3, 3, 0),
            (1, 1, 1, 0),
            (1, 1, 3, -1),
            (0, 1, 3, 0),
        ] {
            let mut p = HotspotProbe::default();
            assert!(
                read_pair(
                    &mut p,
                    |m| {
                        metadata(m);
                        m.primary[1] = i;
                        m.channels[1].kind = kind;
                        m.mask = mask;
                        rc
                    },
                    |_| panic!("unexpected sensor query")
                )
                .is_err()
            );
            assert!(p.nvapi_sample_status.is_none());
        }
    }

    #[test]
    fn invalid_sensor_outputs_remain_unknown() {
        for (hot, mask, rc) in [
            (0, 3, 0),
            (20 * 256, 3, 0),
            (i32::MAX, 3, 0),
            (i32::MIN, 3, 0),
            (65 * 256, 1, 0),
            (65 * 256, 3, -1),
        ] {
            let mut p = HotspotProbe::default();
            assert!(
                read_pair(&mut p, metadata, |s| {
                    s.readings[0] = 45 * 256;
                    s.readings[1] = hot;
                    s.mask = mask;
                    rc
                })
                .is_err()
            );
            assert_eq!(p.hotspot_q8, None);
        }
    }

    #[test]
    fn no_fallback_on_denial_or_if_public_sensor_is_present() {
        let mut t = GpuTelemetry {
            provider: GpuTelemetryProvider::Nvml,
            core_temp_c: Some(45),
            hotspot_probe: Some(HotspotProbe {
                nvml_v_status: Some(2),
                nvml_legacy_status: Some(2),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(needs_fallback(&t));
        t.hotspot_temp_c = Some(61);
        assert!(!needs_fallback(&t));
        t.hotspot_temp_c = None;
        t.hotspot_probe.as_mut().unwrap().nvml_v_status = Some(4);
        assert!(!needs_fallback(&t));
        assert_eq!(unique(&[("A".into(), 1), ("a".into(), 2)], "a"), None);
        assert_eq!(unique(&[("A".into(), 1), ("B".into(), 2)], "b"), Some(2));
    }
}
