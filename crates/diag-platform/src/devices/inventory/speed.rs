//! Hub IOCTLs only return information. No configuration, port cycle or reset.
//! A controller/port's USB 3 support says nothing about device speed. Require
//! an exact driver-key and VID/PID match before trusting a speed response.
use super::properties::{dword, string, text, wide_list};
use diag_model::{DeviceEntry, UsbDeviceDetail};
use std::{collections::HashMap, mem::offset_of};
use windows::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::*, Usb::*},
        Foundation::HANDLE,
        Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
        System::IO::DeviceIoControl,
    },
    core::{HSTRING, Owned},
};

struct Hub {
    path: String,
    handle: Owned<HANDLE>,
}

#[derive(Clone)]
struct HubPort {
    vid: String,
    container: Option<[u8; 16]>,
    link: String,
    index: u32,
    companion: Option<(String, u32)>,
    downstream: Option<(String, String)>,
    superspeed: bool,
}

impl HubPort {
    fn matches(&self, other: &HubPort) -> bool {
        if self.vid != other.vid || !other.superspeed {
            return false;
        }
        if let Some((link, port)) = &self.companion {
            // A controller-supplied companion always takes precedence over
            // the container fallback, even if the companion is disconnected.
            return *link == other.link && *port == other.index;
        }
        if let (Some((our, peer)), Some((their, target))) = (&self.downstream, &other.downstream) {
            return our == target && their == peer;
        }
        self.container.is_some() && self.container == other.container
    }
}

#[derive(Default)]
pub(super) struct Hubs {
    handles: HashMap<u32, Option<Hub>>,
    ports: HashMap<String, HubPort>,
}
impl Hubs {
    pub(super) fn enrich(&mut self, node: u32, id: &str, usb: &mut UsbDeviceDetail) {
        let (Some(vid), Some(pid)) = (&usb.vid, &usb.pid) else {
            return;
        };
        // A composite function is not independently connected to a hub port.
        // Do not count the parent's downgrade once per interface.
        if id
            .split('\\')
            .nth(1)
            .is_none_or(|s| s.to_ascii_uppercase().contains("&MI_"))
        {
            return;
        }
        let Some(index) = dword(node, DEVPKEY_Device_Address).filter(|p| (1..=255).contains(p))
        else {
            return;
        };
        let Some(key) = string(node, DEVPKEY_Device_Driver) else {
            return;
        };
        let mut parent = 0;
        // SAFETY: one writable parent devinst, captured from this inventory pass.
        if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS {
            return;
        }
        let Some(hub) = self
            .handles
            .entry(parent)
            .or_insert_with(|| open_hub(parent))
            .as_ref()
        else {
            return;
        };
        if let Some((speed, slower, is_hub)) = query(*hub.handle, index, &key, vid, pid) {
            usb.reported_speed = Some(speed.into());
            usb.is_superspeed_capable_downgraded = slower;
            if is_hub && (slower || speed.starts_with("SuperSpeed")) {
                let companion = companion(*hub.handle, index);
                let link = hub.path.clone();
                let downstream = if companion.is_none() {
                    self.handles
                        .entry(node)
                        .or_insert_with(|| open_hub(node))
                        .as_ref()
                        .and_then(downstream_peer)
                } else {
                    None
                };
                self.ports.insert(
                    id.to_owned(),
                    HubPort {
                        vid: vid.clone(),
                        container: super::properties::container(node),
                        link,
                        downstream,
                        index,
                        companion,
                        superspeed: !slower,
                    },
                );
            }
        }
    }
    pub(super) fn resolve_companions(&self, devices: &mut [DeviceEntry]) {
        // A USB 3 hub normally exposes *two* hub nodes. The high-speed
        // half is healthy when its SuperSpeed peer is demonstrably present.
        for device in devices {
            let Some(usb) = &mut device.usb_detail else {
                continue;
            };
            if !usb.is_superspeed_capable_downgraded {
                continue;
            }
            let Some(port) = self.ports.get(&device.instance_id) else {
                continue;
            };
            let paired = self
                .ports
                .values()
                .filter(|other| port.matches(other))
                .count()
                == 1;
            let empty = !paired
                && port.companion.as_ref().is_some_and(|(link, index)| {
                    self.handles
                        .values()
                        .flatten()
                        .find(|hub| hub.path == *link)
                        .is_some_and(|hub| empty_port(*hub.handle, *index))
                });
            // Unknown peer state on a two-bus hub cannot establish a
            // downgrade. Only an explicitly disconnected companion can.
            usb.is_superspeed_capable_downgraded = empty;
            if !paired
                && !empty
                && let Some(label) = &mut usb.reported_speed
            {
                label.push_str(" · Hub peer N/A");
            }
        }
    }
}

fn link_key(s: &str) -> String {
    s.strip_prefix(r"\\?\")
        .or_else(|| s.strip_prefix(r"\??\"))
        .or_else(|| s.strip_prefix(r"\DosDevices\"))
        .unwrap_or(s)
        .to_ascii_uppercase()
}

fn downstream_peer(hub: &Hub) -> Option<(String, String)> {
    // Integrated controller ports can omit companion data. In that case the
    // downstream ports of *both* hub functions may still link to each other.
    let mut info = [0u8; size_of::<USB_HUB_INFORMATION_EX>()];
    let mut used = 0u32;
    // SAFETY: borrowed hub, fixed read-only request and writable SDK-size reply.
    unsafe {
        DeviceIoControl(
            *hub.handle,
            IOCTL_USB_GET_HUB_INFORMATION_EX,
            None,
            0,
            Some(info.as_mut_ptr().cast()),
            info.len() as u32,
            Some(&mut used),
            None,
        )
    }
    .ok()?;
    let n = u16::from_le_bytes(
        *info
            .get(..used as usize)?
            .get(offset_of!(USB_HUB_INFORMATION_EX, HighestPortNumber)..)?
            .first_chunk()?,
    );
    // Bound requests even for malformed hub responses.
    let (peer, _) = (1..=n.min(16)).find_map(|i| companion(*hub.handle, i.into()))?;
    Some((hub.path.clone(), peer))
}

fn empty_port(hub: HANDLE, index: u32) -> bool {
    type Reply = USB_NODE_CONNECTION_INFORMATION_EX;
    let mut input = [0u8; size_of::<Reply>()];
    input[..4].copy_from_slice(&index.to_le_bytes());
    let mut output = [0u8; 4096];
    let mut used = 0u32;
    // SAFETY: checked interface link and port, read-only query with distinct buffers.
    if unsafe {
        DeviceIoControl(
            hub,
            IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX,
            Some(input.as_ptr().cast()),
            input.len() as u32,
            Some(output.as_mut_ptr().cast()),
            output.len() as u32,
            Some(&mut used),
            None,
        )
    }
    .is_err()
    {
        return false;
    }
    output.get(..used as usize).is_some_and(|data| {
        word(data, 0) == Some(index)
            && word(data, offset_of!(Reply, ConnectionStatus)) == Some(NoDeviceConnected.0 as u32)
    })
}

fn companion(hub: HANDLE, index: u32) -> Option<(String, u32)> {
    // The returned symbolic link is compared
    // with a previously verified hub link; never use it for CreateFile.
    type Connector = USB_PORT_CONNECTOR_PROPERTIES;
    let mut input = [0; size_of::<Connector>()];
    input[..4].copy_from_slice(&index.to_le_bytes());
    let mut output = [0u8; 4096];
    let mut used = 0u32;
    // SAFETY: live borrowed hub, fixed read-only query, companion index 0,
    // disjoint initialized buffers of the supplied sizes, synchronous result.
    unsafe {
        DeviceIoControl(
            hub,
            IOCTL_USB_GET_PORT_CONNECTOR_PROPERTIES,
            Some(input.as_ptr().cast()),
            input.len() as u32,
            Some(output.as_mut_ptr().cast()),
            output.len() as u32,
            Some(&mut used),
            None,
        )
    }
    .ok()?;
    let bytes = output.get(..used as usize)?;
    if word(bytes, 0)? != index {
        return None;
    }
    let actual = word(bytes, offset_of!(Connector, ActualLength))? as usize;
    let port = u16::from_le_bytes(
        *bytes
            .get(offset_of!(Connector, CompanionPortNumber)..)?
            .first_chunk()?,
    );
    if !(1..=255).contains(&port) {
        return None;
    }
    let link = text(bytes.get(offset_of!(Connector, CompanionHubSymbolicLinkName)..actual)?)?;
    Some((link_key(&link), u32::from(port)))
}

fn hub_path(s: &str) -> bool {
    s.strip_prefix(r"\\?\").is_some_and(|rest| {
        !rest.contains(['\\', '/', '\0', ':'])
            && rest
                .to_ascii_lowercase()
                .ends_with("#{f18a0e88-c30c-11d0-8815-00a0c906bed8}")
            && rest.split('#').count() >= 4
    })
}

fn open_hub(node: u32) -> Option<Hub> {
    let mut id = [0u16; 512];
    // SAFETY: binding derives length from id, only used on success.
    if unsafe { CM_Get_Device_IDW(node, &mut id, 0) } != CR_SUCCESS {
        return None;
    }
    let id = HSTRING::from_wide(id.get(..id.iter().position(|n| *n == 0)?)?);
    if id.is_empty() {
        return None;
    }
    let class = &GUID_DEVINTERFACE_USB_HUB;
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    let list = wide_list(
        // SAFETY: the class and terminated instance ID outlive both calls.
        |count| unsafe { CM_Get_Device_Interface_List_SizeW(count, class, &id, flags) },
        // SAFETY: the output slice and its exact code-unit length remain valid.
        |buf| unsafe { CM_Get_Device_Interface_ListW(class, &id, buf, flags) },
        65536,
    )
    .ok()?;
    for units in list.split(|n| *n == 0).take_while(|s| !s.is_empty()) {
        let path = String::from_utf16(units).ok()?;
        if !hub_path(&path) {
            continue;
        }
        // SAFETY: only a verified, currently registered hub interface path,
        // desired access zero and OPEN_EXISTING. Never create or write a file.
        if let Ok(handle) = unsafe {
            CreateFileW(
                &HSTRING::from(path.as_str()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                Default::default(),
                None,
            )
        } {
            // SAFETY: unique owner after successful CreateFileW.
            let handle = unsafe { Owned::new(handle) };
            return Some(Hub {
                path: link_key(&path),
                handle,
            });
        }
    }
    None
}

fn query(
    hub: HANDLE,
    index: u32,
    key: &str,
    vid: &str,
    pid: &str,
) -> Option<(&'static str, bool, bool)> {
    // Separate input/output buffers. METHOD_BUFFERED initializes the system
    // buffer from input, which must be at least the fixed SDK struct size.
    let read = |code: u32, input: &[u8], output: &mut [u8]| -> Option<usize> {
        let mut used = 0u32;
        // SAFETY: synchronous call on a live hub handle, fixed query IOCTLs,
        // initialized disjoint buffers limited to 4096 bytes and exact lengths.
        unsafe {
            DeviceIoControl(
                hub,
                code,
                Some(input.as_ptr().cast()),
                input.len() as u32,
                Some(output.as_mut_ptr().cast()),
                output.len() as u32,
                Some(&mut used),
                None,
            )
        }
        .ok()?;
        let len = used as usize;
        (len <= output.len() && output.get(..4)? == index.to_le_bytes()).then_some(len)
    };
    let mut request = [0; size_of::<USB_NODE_CONNECTION_INFORMATION_EX>()];
    request[..4].copy_from_slice(&index.to_le_bytes());
    let mut response = [0u8; 4096];
    let length = read(
        IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX,
        &request,
        &mut response,
    )?;
    let speed = matched_speed(&response[..length], vid, pid)?;
    let is_hub = response[offset_of!(USB_NODE_CONNECTION_INFORMATION_EX, DeviceIsHub)] != 0;

    let mut v2 = [0; size_of::<USB_NODE_CONNECTION_INFORMATION_EX_V2>()];
    const LEN: u32 = size_of::<USB_NODE_CONNECTION_INFORMATION_EX_V2>() as u32;
    v2[..4].copy_from_slice(&index.to_le_bytes());
    v2[4..8].copy_from_slice(&LEN.to_le_bytes());
    // Caller supports USB 3.0 (USB_PROTOCOLS.Usb300).
    v2[8..12].copy_from_slice(&4u32.to_le_bytes());
    let mut v2out = [0; size_of::<USB_NODE_CONNECTION_INFORMATION_EX_V2>()];
    let flags = read(
        IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX_V2,
        &v2,
        &mut v2out,
    )
    .filter(|len| *len == LEN as usize && v2out[4..8] == LEN.to_le_bytes())
    .and_then(|_| {
        word(
            &v2out,
            offset_of!(USB_NODE_CONNECTION_INFORMATION_EX_V2, Flags),
        )
    });
    let mut check = [0; size_of::<USB_NODE_CONNECTION_DRIVERKEY_NAME>()];
    check[..4].copy_from_slice(&index.to_le_bytes());
    response.fill(0);
    let length = read(
        IOCTL_USB_GET_NODE_CONNECTION_DRIVERKEY_NAME,
        &check,
        &mut response,
    )?;
    let actual = word(
        &response[..length],
        offset_of!(USB_NODE_CONNECTION_DRIVERKEY_NAME, ActualLength),
    )? as usize;
    let value =
        text(response.get(
            offset_of!(USB_NODE_CONNECTION_DRIVERKEY_NAME, DriverKeyName)..actual.min(length),
        )?)?;
    if actual > length || !value.eq_ignore_ascii_case(key) {
        return None;
    }
    let (label, slow) = decode(speed, flags)?;
    Some((label, slow, is_hub))
}

fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(offset..)?.first_chunk()?))
}
fn matched_speed(bytes: &[u8], vid: &str, pid: &str) -> Option<u8> {
    type Reply = USB_NODE_CONNECTION_INFORMATION_EX;
    type Descriptor = USB_DEVICE_DESCRIPTOR;
    if word(bytes, offset_of!(Reply, ConnectionStatus))? != DeviceConnected.0 as u32 {
        return None;
    }
    let desc = bytes
        .get(offset_of!(Reply, DeviceDescriptor)..)?
        .first_chunk::<{ size_of::<Descriptor>() }>()?;
    if desc[0] as usize != size_of::<Descriptor>()
        || u32::from(desc[1]) != USB_DEVICE_DESCRIPTOR_TYPE
    {
        return None;
    }
    let id = |offset| u16::from_le_bytes([desc[offset], desc[offset + 1]]);
    if id(offset_of!(Descriptor, idVendor)) != u16::from_str_radix(vid, 16).ok()?
        || id(offset_of!(Descriptor, idProduct)) != u16::from_str_radix(pid, 16).ok()?
    {
        return None;
    }
    bytes.get(offset_of!(Reply, Speed)).copied()
}

fn decode(speed: u8, v2: Option<u32>) -> Option<(&'static str, bool)> {
    // See usbioctl.h USB_NODE_CONNECTION_INFORMATION_EX_V2_FLAGS. The EX
    // reply can cap the reported speed at High even for a USB 3 device.
    let flags = v2.unwrap_or_default();
    if flags & 4 != 0 {
        return Some(("SuperSpeedPlus (USB 3.x)", false));
    }
    if flags & 1 != 0 || i32::from(speed) == UsbSuperSpeed.0 {
        return Some(("SuperSpeed (USB 3.x)", false));
    }
    let capable = flags & 0b1010 != 0;
    let speed = USB_DEVICE_SPEED(speed.into());
    let label = if speed == UsbHighSpeed && v2.is_some() {
        "High-Speed (USB 2.0)"
    } else if speed == UsbFullSpeed {
        "Full-Speed (12 Mb/s)"
    } else if speed == UsbLowSpeed {
        "Low-Speed (1.5 Mb/s)"
    } else {
        return None;
    };
    Some((label, capable))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_dual_bus_hub_without_an_observed_empty_port_is_not_a_downgrade() {
        let mut hubs = Hubs::default();
        let link = link_key(r"\\?\USB#ROOT_HUB30#test");
        let low = HubPort {
            vid: "05E3".into(),
            container: Some([1; 16]),
            link: link.clone(),
            index: 4,
            companion: Some((link_key(r"\??\usb#root_hub30#test"), 20)),
            superspeed: false,
            downstream: None,
        };
        let mut other = HubPort {
            index: 20,
            companion: None,
            superspeed: true,
            ..low.clone()
        };
        let mut rows = [DeviceEntry {
            instance_id: "low".into(),
            usb_detail: Some(UsbDeviceDetail {
                is_superspeed_capable_downgraded: true,
                ..Default::default()
            }),
            ..Default::default()
        }];
        hubs.ports.insert("low".into(), low.clone());
        hubs.resolve_companions(&mut rows);
        assert!(
            !rows[0]
                .usb_detail
                .as_ref()
                .unwrap()
                .is_superspeed_capable_downgraded
        );
        rows[0]
            .usb_detail
            .as_mut()
            .unwrap()
            .is_superspeed_capable_downgraded = true;
        hubs.ports.insert("peer".into(), other.clone());
        hubs.resolve_companions(&mut rows);
        assert!(
            !rows[0]
                .usb_detail
                .as_ref()
                .unwrap()
                .is_superspeed_capable_downgraded
        );
        other.index = 21;
        assert!(!low.matches(&other));
        let fallback = HubPort {
            companion: None,
            ..low
        };
        assert!(fallback.matches(&other));
        other.container = None;
        assert!(!fallback.matches(&other));
        let integrated = HubPort {
            downstream: Some(("left".into(), "right".into())),
            container: None,
            ..fallback
        };
        other.downstream = Some(("right".into(), "left".into()));
        assert!(integrated.matches(&other));
        other.downstream = Some(("unrelated".into(), "left".into()));
        assert!(!integrated.matches(&other));
    }
    #[test]
    fn only_report_a_downgrade_with_positive_device_capability() {
        assert_eq!(decode(2, None), None);
        assert_eq!(decode(2, Some(0)), Some(("High-Speed (USB 2.0)", false)));
        assert_eq!(decode(2, Some(2)), Some(("High-Speed (USB 2.0)", true)));
        assert_eq!(decode(2, Some(3)), Some(("SuperSpeed (USB 3.x)", false)));
        assert_eq!(
            decode(2, Some(15)),
            Some(("SuperSpeedPlus (USB 3.x)", false))
        );
        assert_eq!(decode(255, Some(2)), None);
    }
    #[test]
    fn connection_index_is_not_enough_to_identify_a_hot_swapped_device() {
        type Reply = USB_NODE_CONNECTION_INFORMATION_EX;
        let mut data = [0; size_of::<Reply>()];
        data[offset_of!(Reply, ConnectionStatus)] = 1;
        data[offset_of!(Reply, Speed)] = 2;
        let d = offset_of!(Reply, DeviceDescriptor);
        data[d] = 18;
        data[d + 1] = 1;
        data[d + 8..d + 12].copy_from_slice(&[0x6d, 0x04, 0x2b, 0xc5]);
        assert_eq!(matched_speed(&data, "046D", "C52B"), Some(2));
        assert_eq!(matched_speed(&data, "046D", "C52C"), None);
        assert_eq!(matched_speed(&data[..16], "046D", "C52B"), None);
        data[offset_of!(Reply, ConnectionStatus)] = 0;
        assert_eq!(matched_speed(&data, "046D", "C52B"), None);
    }
    #[test]
    fn only_hub_interface_links_are_opened() {
        assert!(hub_path(
            r"\\?\USB#ROOT_HUB30#4&1&0&0#{f18a0e88-c30c-11d0-8815-00a0c906bed8}"
        ));
        for path in [
            r"\\?\GLOBALROOT\Device\PhysicalDrive0",
            r"\\.\C:",
            r"C:\Hub",
            r"\\?\usb#x#y#{private}",
        ] {
            assert!(!hub_path(path))
        }
    }
}
