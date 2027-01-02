//! Interface snapshots are bound to a LUID. The index is checked as a
//! second condition because Windows may recycle indices on driver restart.
use super::*;
use crate::wireless::{Wlan, is_physical_lan, lan_mib};
use crossbeam_channel::{Receiver, Sender};
use windows::Win32::NetworkManagement::{
    IpHelper::{GetIfEntry2, IF_TYPE_IEEE80211, MIB_IF_ROW2},
    Ndis::{IfOperStatusUp, NET_LUID_LH},
    WiFi::{
        WLAN_CONNECTION_ATTRIBUTES, wlan_intf_opcode_current_connection, wlan_intf_opcode_rssi,
    },
};

pub(super) fn row(luid: u64, index: u32) -> Option<MIB_IF_ROW2> {
    if luid == 0 {
        return None;
    }
    let mut data = MIB_IF_ROW2 {
        InterfaceLuid: NET_LUID_LH { Value: luid },
        ..Default::default()
    };
    // SAFETY: the LUID selector and fixed-size output match GetIfEntry2.
    let result = unsafe { GetIfEntry2(&mut data) };
    // SAFETY: Value is the raw u64 field of the initialized LUID.
    (result.0 == 0 && data.InterfaceIndex == index && unsafe { data.InterfaceLuid.Value } == luid)
        .then_some(data)
}

fn wifi(row: &MIB_IF_ROW2) -> bool {
    row.Type == IF_TYPE_IEEE80211 && row.InterfaceAndOperStatusFlags._bitfield & 3 == 1
}

pub(super) fn active_hardware(row: &MIB_IF_ROW2) -> bool {
    row.OperStatus == IfOperStatusUp && (is_physical_lan(row) || wifi(row))
}

fn rssi(wlan: &Wlan, row: &MIB_IF_ROW2) -> Option<i32> {
    let (data, size) = wlan.query(&row.InterfaceGuid, wlan_intf_opcode_rssi)?;
    if size < size_of::<i32>() {
        return None;
    }
    // SAFETY: this opcode returns a signed LONG, and data owns the bytes.
    let dbm = unsafe { data.as_ptr().cast::<i32>().read_unaligned() };
    (-127..0).contains(&dbm).then_some(dbm)
}

fn ssid(wlan: &Wlan, row: &MIB_IF_ROW2) -> Option<String> {
    let (data, size) = wlan.query(&row.InterfaceGuid, wlan_intf_opcode_current_connection)?;
    if size < size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
        return None;
    }
    // SAFETY: the complete fixed-size connection descriptor is present.
    let attrs = unsafe {
        data.as_ptr()
            .cast::<WLAN_CONNECTION_ATTRIBUTES>()
            .read_unaligned()
    };
    let id = attrs.wlanAssociationAttributes.dot11Ssid;
    let raw = id.ucSSID.get(..id.uSSIDLength as usize)?;
    let safe = String::from_utf8_lossy(raw).replace(char::is_control, "�");
    (!safe.is_empty()).then_some(safe)
}

fn medium(row: &MIB_IF_ROW2, wlan: Option<&Wlan>, ssid: Option<String>) -> ActiveNetworkMedium {
    let text = &row.Alias[..row
        .Alias
        .iter()
        .position(|c| *c == 0)
        .unwrap_or(row.Alias.len())];
    let name = String::from_utf16_lossy(text).replace(char::is_control, " ");
    let link_speed_mbps = [row.TransmitLinkSpeed, row.ReceiveLinkSpeed]
        .into_iter()
        .filter(|b| (1_000_000..u64::MAX).contains(b))
        .min()
        .map(|b| b / 1_000_000);
    if is_physical_lan(row) {
        ActiveNetworkMedium::WiredLan {
            name,
            link_speed_mbps,
        }
    } else if wifi(row) {
        ActiveNetworkMedium::Wifi {
            name,
            link_speed_mbps,
            ssid,
            rssi_dbm: wlan.and_then(|w| rssi(w, row)),
        }
    } else {
        ActiveNetworkMedium::Unknown
    }
}

pub(super) fn initial(row: &MIB_IF_ROW2, preview: bool) -> ActiveNetworkMedium {
    let wlan = wifi(row).then(Wlan::open).flatten();
    let id = if preview {
        None
    } else {
        wlan.as_ref().and_then(|w| ssid(w, row))
    };
    medium(row, wlan.as_ref(), id)
}

pub(super) type Request = (Instant, Sender<PingLocalSnapshot>);

pub(super) fn observe(
    route: &PingRoute,
    targets: [Ipv4Addr; 2],
    requests: Receiver<Request>,
    interval: Duration,
) {
    let wlan = matches!(route.medium, ActiveNetworkMedium::Wifi { .. })
        .then(Wlan::open)
        .flatten();
    let mut network = match &route.medium {
        ActiveNetworkMedium::Wifi { ssid, .. } => ssid.clone(),
        _ => None,
    };
    let mut last = Instant::now();
    while let Ok((issued, tx)) = requests.recv() {
        if issued.elapsed() >= interval
            || route::interface(targets[0]) != Some(route.interface_index)
            || (!route.split_route && route::interface(targets[1]) != Some(route.interface_index))
        {
            continue;
        }
        let Some(row) = row(route.interface_luid, route.interface_index) else {
            continue;
        };
        if row.OperStatus != IfOperStatusUp {
            continue;
        }
        if last.elapsed() >= Duration::from_secs(1) {
            network = wlan.as_ref().and_then(|w| ssid(w, &row));
            last = Instant::now();
        }
        let result = PingLocalSnapshot {
            medium: medium(&row, wlan.as_ref(), network.clone()),
            mib: is_physical_lan(&row).then(|| lan_mib(&row)),
            ..Default::default()
        };
        // Don't attribute stale data to a new sweep if a provider stalled.
        if issued.elapsed() < interval {
            let _ = tx.try_send(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn virtual_ethernet_does_not_implicate_the_cable() {
        let row = MIB_IF_ROW2 {
            Type: 6,
            TransmitLinkSpeed: 2_500_000_000,
            ..Default::default()
        };
        assert_eq!(medium(&row, None, None), ActiveNetworkMedium::Unknown);
    }
}
