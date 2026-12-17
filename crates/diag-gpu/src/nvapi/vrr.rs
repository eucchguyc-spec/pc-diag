//! NVAPI generic monitor capabilities describe support independently of the
//! current display settings or whether an application has requested VRR.
use super::Session;
use diag_model::{DisplayOutputReport, GpuAdapterReport, GpuAndDisplayReport, VrrEvidence};
use std::{
    collections::BTreeMap,
    ffi::{CString, c_char, c_void},
    mem::transmute,
};

// NVIDIA nvapi_interface.h and nvapi.h, Display Control Interface.
type DisplayId = unsafe extern "C" fn(*const c_char, *mut u32) -> i32;
type GetCapabilities = unsafe extern "C" fn(u32, *mut MonitorCapabilitiesV1) -> i32;
type GetState = unsafe extern "C" fn(u32, *mut VrrInfoV1) -> i32;
const DISPLAY_ID_BY_NAME: u32 = 0xae45_7190;
const GET_MONITOR_CAPABILITIES: u32 = 0x3b05_c7e1;
const GET_VRR_INFO: u32 = 0xdf8f_da57;
const GENERIC: u32 = 0x1002;

#[repr(C)]
struct MonitorCapabilitiesV1 {
    version: u32,
    size: u16,
    padding: [u8; 2],
    info_type: u32,
    connector_type: u32,
    valid: u8,
    // NV_MONITOR_CAPS_VSDB is the largest union member. Generic caps use byte 0.
    data: [u8; 49],
    tail: [u8; 2],
}

impl MonitorCapabilitiesV1 {
    const VERSION: u32 = size_of::<Self>() as u32 | (1 << 16);

    fn new() -> Self {
        Self {
            version: Self::VERSION,
            size: size_of::<Self>() as u16,
            padding: [0; 2],
            info_type: GENERIC,
            connector_type: 0,
            valid: 0,
            data: [0; 49],
            tail: [0; 2],
        }
    }

    fn generic(&self) -> Option<u8> {
        (self.version == Self::VERSION
            && usize::from(self.size) == size_of::<Self>()
            && self.info_type == GENERIC
            && self.valid & 1 != 0)
            .then_some(self.data[0])
    }
}

#[repr(C)]
#[derive(Default)]
struct VrrInfoV1 {
    version: u32,
    flags: u32,
    reserved: [u32; 4],
}

impl VrrInfoV1 {
    const VERSION: u32 = size_of::<Self>() as u32 | (1 << 16);
}

fn apply(
    display: &mut DisplayOutputReport,
    caps: Option<(i32, MonitorCapabilitiesV1)>,
    state: Option<(i32, VrrInfoV1)>,
) {
    let mut evidence = VrrEvidence {
        edid: display.vrr.edid.or(display.vrr_supported.filter(|&v| v)),
        capabilities_status: caps.as_ref().map(|c| c.0),
        state_status: state.as_ref().map(|s| s.0),
        ..Default::default()
    };
    if let Some((0, packet)) = caps {
        evidence.capabilities_flags = packet.generic();
    }
    if let Some((0, packet)) = state
        && packet.version == VrrInfoV1::VERSION
    {
        evidence.state_flags = Some(packet.flags);
    }

    // supportVRR and currentlyCapableOfVRR are distinct bits. Active, possible
    // or in-mode can corroborate support. A request or indicator cannot.
    let supported = evidence.capabilities_flags.map(|f| f & 1 != 0);
    let capable = evidence.capabilities_flags.map(|f| f & 0x10 != 0);
    let active_or_possible = evidence.state_flags.is_some_and(|f| f & 0x13 != 0);
    let advertised = evidence.edid == Some(true);
    let (support, source) = match supported {
        Some(false) if advertised || active_or_possible || capable == Some(true) => {
            (None, Some("Conflict"))
        }
        Some(value) => (Some(value), Some("NvapiMonitorCaps")),
        None if advertised => (Some(true), Some("Edid")),
        None if active_or_possible => (Some(true), Some("NvapiVrrState")),
        None => (None, None),
    };
    evidence.currently_capable = capable.or(active_or_possible.then_some(true));
    evidence.source = source.map(String::from);
    display.vrr_supported = support;
    display.vrr = evidence;
}

fn eligible(d: &DisplayOutputReport, adapters: &[GpuAdapterReport]) -> bool {
    !d.display_name.is_empty()
        && d.display_name.is_ascii()
        && !d.adapter_luid.is_empty()
        && adapters.iter().any(|a| {
            a.vendor_id == 0x10de
                && !a.is_software
                && (a.luid == d.adapter_luid || a.alias_luids.contains(&d.adapter_luid))
        })
}

pub(super) fn enrich(api: &Session, report: &mut GpuAndDisplayReport) {
    // SAFETY: public NVAPI IDs, C calling convention and versioned packet
    // types from nvapi.h. Missing entry points are nullable. All pointers
    // stay local to this borrow of the initialized session and its DLL.
    let (lookup, get_caps, get_state) = unsafe {
        (
            transmute::<*mut c_void, Option<DisplayId>>(api.resolve(DISPLAY_ID_BY_NAME)),
            transmute::<*mut c_void, Option<GetCapabilities>>(
                api.resolve(GET_MONITOR_CAPABILITIES),
            ),
            transmute::<*mut c_void, Option<GetState>>(api.resolve(GET_VRR_INFO)),
        )
    };
    let Some(lookup) = lookup else { return };
    // A GDI name can identify several targets in a clone group. NVAPI's
    // name lookup resolves only one of them, so skip ambiguous names.
    let mut names = BTreeMap::new();
    for d in &report.displays {
        *names
            .entry(d.display_name.to_ascii_uppercase())
            .or_insert(0usize) += 1;
    }
    for d in &mut report.displays {
        if !eligible(d, &report.adapters)
            || names.get(&d.display_name.to_ascii_uppercase()) != Some(&1)
        {
            continue;
        }
        let Ok(name) = CString::new(d.display_name.as_str()) else {
            continue;
        };
        let mut id = 0;
        // SAFETY: ASCII NUL-terminated GDI name and one writable NvU32.
        if unsafe { lookup(name.as_ptr(), &mut id) } != 0 {
            continue;
        }
        let caps = get_caps.map(|get| {
            let mut packet = MonitorCapabilitiesV1::new();
            // SAFETY: id belongs to this session. The V1 packet has room
            // for the full union and requests only NV_MONITOR_CAPS_TYPE_GENERIC.
            let status = unsafe { get(id, &mut packet) };
            (status, packet)
        });
        let state = get_state.map(|get| {
            let mut packet = VrrInfoV1 {
                version: VrrInfoV1::VERSION,
                ..Default::default()
            };
            // SAFETY: same session and display, initialized NV_GET_VRR_INFO_V1.
            let status = unsafe { get(id, &mut packet) };
            (status, packet)
        });
        apply(d, caps, state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(flags: u8) -> MonitorCapabilitiesV1 {
        let mut packet = MonitorCapabilitiesV1::new();
        packet.valid = 1;
        packet.data[0] = flags;
        packet
    }
    fn state(flags: u32) -> VrrInfoV1 {
        VrrInfoV1 {
            version: VrrInfoV1::VERSION,
            flags,
            ..Default::default()
        }
    }

    #[test]
    fn packet_layout_matches_nvidia_v1() {
        use std::mem::offset_of;
        assert_eq!(MonitorCapabilitiesV1::VERSION, 0x0001_0044);
        assert_eq!(offset_of!(MonitorCapabilitiesV1, info_type), 8);
        assert_eq!(offset_of!(MonitorCapabilitiesV1, valid), 16);
        assert_eq!(offset_of!(MonitorCapabilitiesV1, data), 17);
        assert_eq!(VrrInfoV1::VERSION, 0x0001_0018);
    }

    #[test]
    fn explicit_support_is_independent_of_current_settings_and_requests() {
        for (bits, flags, support, current) in [
            (0, 0, false, false),
            (0, 0x0c, false, false),
            (1, 0, true, false),
            (0x11, 0x12, true, true),
        ] {
            let mut d = DisplayOutputReport::default();
            apply(&mut d, Some((0, caps(bits))), Some((0, state(flags))));
            assert_eq!(d.vrr_supported, Some(support));
            assert_eq!(d.vrr.currently_capable, Some(current));
            assert_eq!(d.vrr.capabilities_flags, Some(bits));
            assert_eq!(d.vrr.state_flags, Some(flags));
            assert_eq!(d.vrr.source.as_deref(), Some("NvapiMonitorCaps"));
        }
    }

    #[test]
    fn failed_absent_or_invalid_queries_never_prove_lack_of_support() {
        let mut wrong_type = caps(0);
        wrong_type.info_type = 0x1000;
        let mut d = DisplayOutputReport::default();
        d.vrr.edid = Some(false);
        for packet in [
            None,
            Some((0, MonitorCapabilitiesV1::new())),
            Some((0, wrong_type)),
        ] {
            apply(&mut d, packet, Some((0, state(0))));
            assert_eq!(d.vrr_supported, None);
            assert_eq!(d.vrr.edid, Some(false));
            assert_eq!(d.vrr.capabilities_flags, None);
        }
        apply(&mut d, Some((-5, caps(0x11))), Some((-6, state(0x12))));
        assert_eq!(d.vrr_supported, None);
        assert_eq!(d.vrr.capabilities_status, Some(-5));
        assert_eq!(d.vrr.state_status, Some(-6));
        assert_eq!(d.vrr.state_flags, None);
        assert_eq!(d.vrr.currently_capable, None);
    }

    #[test]
    fn positive_evidence_falls_back_independently_and_conflicts_stay_unknown() {
        for (edid, state_bits, cap_bits, support, source) in [
            (None, 2, None, Some(true), "NvapiVrrState"),
            (Some(true), 0, None, Some(true), "Edid"),
            (Some(true), 0, Some(0), None, "Conflict"),
            (None, 1, Some(0), None, "Conflict"),
            (None, 0, Some(0x10), None, "Conflict"),
        ] {
            let mut d = DisplayOutputReport {
                vrr_supported: edid,
                ..Default::default()
            };
            apply(
                &mut d,
                cap_bits.map(|bits| (0, caps(bits))),
                Some((0, state(state_bits))),
            );
            assert_eq!(d.vrr.edid, edid);
            assert_eq!(d.vrr_supported, support);
            assert_eq!(d.vrr.source.as_deref(), Some(source));
        }
    }

    #[test]
    fn verified_nvidia_alias_is_checked_even_with_edid_evidence() {
        let mut adapters = [GpuAdapterReport {
            vendor_id: 0x10de,
            luid: "1".into(),
            alias_luids: vec!["2".into()],
            ..Default::default()
        }];
        let mut d = DisplayOutputReport {
            adapter_luid: "2".into(),
            display_name: r"\\.\DISPLAY1".into(),
            vrr_supported: Some(true),
            ..Default::default()
        };
        assert!(eligible(&d, &adapters));
        d.adapter_luid = "3".into();
        assert!(!eligible(&d, &adapters));
        d.adapter_luid = "1".into();
        adapters[0].vendor_id = 0x8086;
        assert!(!eligible(&d, &adapters));
    }
}
