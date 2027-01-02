//! Match a Net-class devnode to its current MIB row by NetCfgInstanceId.
//! Never join on display name or on a reusable interface index.
use diag_model::{LanAdapterInfo as Lan, LanMibCounters, LanOperStatus as Status};
use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        NetworkManagement::{
            IpHelper::{
                ConvertInterfaceGuidToLuid, GetIfEntry2, IF_TYPE_ETHERNET_CSMACD, MIB_IF_ROW2,
            },
            Ndis::*,
        },
    },
    core::GUID,
};

pub fn is_physical_lan(row: &MIB_IF_ROW2) -> bool {
    // netioapi.h: bit 0 HardwareInterface, bit 1 FilterInterface.
    row.Type == IF_TYPE_ETHERNET_CSMACD
        && row.InterfaceAndOperStatusFlags._bitfield & 3 == 1
        && row.MediaType == NdisMedium802_3
        && (row.PhysicalMediumType == NdisPhysicalMedium802_3
            || row.PhysicalMediumType == NdisPhysicalMediumUnspecified)
}

pub fn lan_mib(row: &MIB_IF_ROW2) -> LanMibCounters {
    LanMibCounters {
        in_errors: row.InErrors,
        in_discards: row.InDiscards,
        out_errors: row.OutErrors,
        out_discards: row.OutDiscards,
        tx_bytes: row.OutOctets,
        rx_bytes: row.InOctets,
    }
}

fn row(luid: u64) -> Option<MIB_IF_ROW2> {
    if luid == 0 {
        return None;
    }
    let mut row = MIB_IF_ROW2 {
        InterfaceLuid: NET_LUID_LH { Value: luid },
        ..Default::default()
    };
    // SAFETY: zeroed row with a single LUID selector. The API writes one fixed SDK struct.
    (unsafe { GetIfEntry2(&mut row) } == ERROR_SUCCESS && is_physical_lan(&row)).then_some(row)
}

fn apply(lan: &mut Lan, row: &MIB_IF_ROW2) {
    let state = if row.MediaConnectState == MediaConnectStateDisconnected {
        Status::Disconnected
    } else if row.OperStatus == IfOperStatusUp {
        Status::Up
    } else if row.OperStatus == IfOperStatusDown || row.OperStatus == IfOperStatusLowerLayerDown {
        Status::Down
    } else {
        Status::Unknown
    };
    let speed = [row.ReceiveLinkSpeed, row.TransmitLinkSpeed]
        .into_iter()
        .filter(|&bps| bps != u64::MAX && bps >= 1_000_000)
        .min()
        .map(|n| n / 1_000_000);
    lan.set_link(state, speed);
    lan.mib_available = true;
    lan.mib_counters = lan_mib(row);
}

fn identify(guid: &str) -> Option<(u64, MIB_IF_ROW2)> {
    let guid = GUID::try_from(guid.trim_matches(['{', '}'])).ok()?;
    let mut id = NET_LUID_LH::default();
    // SAFETY: GUID and the writable NET_LUID are valid for the synchronous call.
    if unsafe { ConvertInterfaceGuidToLuid(&guid, &mut id) } != ERROR_SUCCESS {
        return None;
    }
    // SAFETY: NET_LUID is an initialized 64-bit bitfield with a u64 view.
    let luid = unsafe { id.Value };
    let data = row(luid)?;
    (data.InterfaceGuid == guid).then_some((luid, data))
}

fn chipset(vid: &str, pid: &str, description: &str) -> (Option<String>, Option<u64>) {
    let s = description.to_ascii_uppercase();
    let compact = s.replace(" G", "G").replace(',', ".");
    let inferred = [
        ("100G", 100000),
        ("50G", 50000),
        ("40G", 40000),
        ("25G", 25000),
        ("10G", 10000),
        ("2.5G", 2500),
        ("5GBE", 5000),
        ("5GBASE", 5000),
        ("5GBPS", 5000),
        ("1000BASE", 1000),
    ]
    .into_iter()
    .find_map(|(token, speed)| {
        // "I210 Gigabit" is not a 10G model. Require a standalone rate.
        compact
            .match_indices(token)
            .any(|(at, _)| {
                compact[..at]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '.')
            })
            .then_some(speed)
    })
    .or_else(|| (s.contains("GIGABIT") || s.contains("GBE")).then_some(1000));
    // Intel igc / e1000e and Realtek r8169 PCI IDs also identify
    // disconnected nodes with no useful friendly name.
    let (hint, max) = match (vid, pid) {
        ("8086", "15F3") => ("Intel I225-V", Some(2500)),
        ("8086", "125C") => ("Intel I226-V", Some(2500)),
        (
            "8086",
            "1570" | "15B8" | "15D8" | "15D6" | "15BE" | "15BC" | "15E0" | "15E2" | "0D4F" | "0D4D"
            | "0D55" | "15FC" | "15FA" | "15F5" | "0DC6" | "1A1F" | "1A1D" | "0DC8" | "550B"
            | "550D" | "550F" | "57A1" | "57B4" | "57B8" | "5511" | "57BA",
        ) => ("Intel I219-V", Some(1000)),
        ("8086", "3100" | "3101" | "3102") => ("Intel Killer 2.5GbE", Some(2500)),
        ("10EC", "8125") => ("Realtek RTL8125", Some(2500)),
        ("10EC", "8168") => ("Realtek RTL8111 / RTL8168", Some(1000)),
        ("10EC", "8126") => ("Realtek RTL8126", Some(5000)),
        ("10EC", "8127") => ("Realtek RTL8127", Some(10000)),
        _ if s.contains("I219-V") => ("Intel I219-V", Some(1000)),
        _ if s.contains("I225-V") => ("Intel I225-V", Some(2500)),
        _ if s.contains("I226-V") => ("Intel I226-V", Some(2500)),
        _ if s.contains("KILLER") => ("Killer", inferred),
        _ if s.contains("AQUANTIA") || s.contains("MARVELL") || matches!(vid, "1D6A" | "11AB") => {
            ("Marvell / Aquantia", inferred)
        }
        ("10EC" | "0BDA", _) => ("Realtek", inferred),
        ("8086", _) => ("Intel", inferred),
        _ => return (None, inferred),
    };
    (Some(hint.to_owned()), max)
}

pub(super) fn adapter(
    mut lan: Lan,
    guid: Option<&str>,
    registry_ethernet: bool,
    description: &str,
    service: &str,
    vid: Option<&str>,
    pid: Option<&str>,
) -> Option<Lan> {
    let s = description.to_ascii_uppercase();
    if [
        "VIRTUAL",
        "HYPER-V",
        "TUNNEL",
        "VPN",
        "TETHERING",
        "REMOTE NDIS",
        "RNDIS",
        "BLUETOOTH",
        "WWAN",
        "WIRELESS",
        "WI-FI",
        "WLAN",
        "虛擬",
        "虚拟",
        "無線",
        "无线",
    ]
    .iter()
    .any(|x| s.contains(x))
    {
        return None;
    }
    let vid = vid.unwrap_or_default();
    let pid = pid.unwrap_or_default();
    let (hint, max) = chipset(vid, pid, &s);
    let svc = service.to_ascii_lowercase();
    let known_driver = [
        "e2fexpress",
        "e2fnexpress",
        "e1dexpress",
        "e1rexpress",
        "rt640x64",
        "rt25cx21",
        "rtcx21x64",
        "rt68cx21x64",
    ]
    .contains(&svc.as_str());
    if lan.online()
        && let Some((luid, data)) = guid.and_then(identify)
    {
        lan.interface_luid = luid;
        apply(&mut lan, &data);
    } else if !registry_ethernet
        && !known_driver
        && max.is_none()
        && !["ETHERNET", "乙太網", "以太网", "有線網", "有线网"]
            .iter()
            .any(|k| s.contains(k))
    {
        return None;
    }
    if !vid.is_empty() && !pid.is_empty() {
        lan.vid_pid = Some(format!("{vid}:{pid}"));
    }
    lan.chipset_hint = hint;
    lan.max_capability_mbps = lan.max_capability_mbps.max(max);
    lan.set_link(lan.oper_status, lan.link_speed_mbps);
    Some(lan)
}

pub(super) fn refresh(adapters: &mut [Lan]) {
    for lan in adapters
        .iter_mut()
        .filter(|a| a.online() && a.interface_luid != 0)
    {
        if let Some(data) = row(lan.interface_luid) {
            apply(lan, &data)
        } else {
            // A failed counter read alone is not evidence of a PnP removal.
            lan.mib_available = false;
            lan.mib_counters = LanMibCounters::default();
            lan.set_link(Status::Unknown, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ghost_and_virtual_devices_are_not_live_links() {
        let d = adapter(
            Lan::default(),
            None,
            false,
            "Realtek PCIe 2.5GbE",
            "",
            Some("10EC"),
            Some("8125"),
        )
        .unwrap();
        assert_eq!(d.max_capability_mbps, Some(2500));
        assert_eq!(d.chipset_hint.as_deref(), Some("Realtek RTL8125"));
        assert_eq!(d.interface_luid, 0);
        assert!(!d.is_speed_degraded);
        assert!(
            adapter(
                Lan::default(),
                None,
                true,
                "Virtual Ethernet",
                "",
                None,
                None
            )
            .is_none()
        );
        assert_eq!(
            chipset("8086", "125C", "Ethernet").0.as_deref(),
            Some("Intel I226-V")
        );
        assert_eq!(
            chipset("8086", "1A1D", "Ethernet").0.as_deref(),
            Some("Intel I219-V")
        );
        assert_eq!(chipset("", "", "Intel 25 GbE Adapter").1, Some(25000));
        assert_eq!(chipset("", "", "Killer 2.5 GbE").1, Some(2500));
        assert_eq!(chipset("", "", "Intel I210 Gigabit").1, Some(1000));
    }
    #[test]
    fn mib_classification_and_link_loss() {
        let mut r = MIB_IF_ROW2 {
            Type: IF_TYPE_ETHERNET_CSMACD,
            OperStatus: IfOperStatusUp,
            ReceiveLinkSpeed: 100_000_000,
            TransmitLinkSpeed: u64::MAX,
            InErrors: 42,
            ..Default::default()
        };
        assert!(!is_physical_lan(&r));
        r.InterfaceAndOperStatusFlags._bitfield = 1;
        assert!(is_physical_lan(&r));
        let mut a = Lan {
            is_present: true,
            max_capability_mbps: Some(2500),
            ..Default::default()
        };
        apply(&mut a, &r);
        assert!(a.is_speed_degraded);
        assert_eq!(a.mib_counters.in_errors, 42);
        r.MediaConnectState = MediaConnectStateDisconnected;
        apply(&mut a, &r);
        assert_eq!(a.oper_status, Status::Disconnected);
        assert_eq!(a.link_speed_mbps, None);
    }
}
