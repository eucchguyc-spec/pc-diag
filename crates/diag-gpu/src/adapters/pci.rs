//! Only use properties of the present display endpoint. An upstream
//! bridge can have different lanes or a different generation.
use diag_model::{GpuAdapterReport, PcieLinkInfo};
use windows::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::*},
        Foundation::DEVPROPKEY,
        Graphics::Dxgi::DXGI_ADAPTER_DESC1,
    },
    core::{GUID, PCWSTR, w},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Address {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

impl Address {
    pub fn new(bus: u32, device: u32, function: u32) -> Option<Self> {
        if bus > 255 || device > 31 || function > 7 || (bus | device | function) == 0 {
            return None;
        }
        Some(Self {
            bus: bus as u8,
            device: device as u8,
            function: function as u8,
        })
    }

    fn from_node(node: u32) -> Option<Self> {
        let bus = number(node, DEVPKEY_Device_BusNumber)?;
        let address = number(node, DEVPKEY_Device_Address)?;
        Self::new(bus, address >> 16, address & 0xffff)
    }
}

pub(super) struct Node {
    devinst: u32,
    instance_id: String,
    pub address: Option<Address>,
}

/// A devnode tied to a specific DXGI LUID by KMT, never by model alone.
#[derive(Clone, Copy)]
pub(super) struct Endpoint {
    devinst: u32,
    pub address: Address,
}

impl Endpoint {
    pub fn bdf(self) -> String {
        let Address {
            bus,
            device,
            function,
        } = self.address;
        format!("{bus:02X}:{device:02X}.{function:X}")
    }

    pub fn link(self) -> Option<PcieLinkInfo> {
        // A stale DEVINST after a hot-unplug must not report another endpoint.
        if Address::from_node(self.devinst)? != self.address {
            return None;
        }
        read_link(self.devinst)
    }
}

pub(super) fn unique_endpoint(
    nodes: &[Node],
    node: Option<&Node>,
    verified: bool,
) -> Option<Endpoint> {
    let node = node.filter(|_| verified)?;
    let address = node.address?;
    // The Windows address tuple here doesn't carry a PCI segment. A repeated
    // tuple across PCI segments cannot be resolved safely by ADL or NVML.
    let mut matches = nodes.iter().filter(|other| other.address == Some(address));
    matches.next()?;
    matches.next().is_none().then_some(Endpoint {
        devinst: node.devinst,
        address,
    })
}

pub(super) fn for_adapter<'a>(
    nodes: &'a [Node],
    desc: &DXGI_ADAPTER_DESC1,
    driver: &super::driver::Driver,
) -> Option<&'a Node> {
    if let Some(id) = &driver.instance_id {
        return nodes.iter().find(|node| {
            node.instance_id.eq_ignore_ascii_case(id)
                && node.address.zip(driver.address).is_none_or(|(a, b)| a == b)
        });
    }
    if driver.indirect && driver.address.is_none() {
        return None;
    }
    find(nodes, desc, driver.address)
}

impl Node {
    pub fn enrich(&self, report: &mut GpuAdapterReport) {
        report.instance_id = Some(self.instance_id.clone());
        report.driver_version = driver_version(self.devinst);
        report.driver_date = driver_date(self.devinst);
        report.pcie_link = read_link(self.devinst);
    }
}

fn read_link(devinst: u32) -> Option<PcieLinkInfo> {
    // pciprop.h, DEFINE_PCI_DEVICE_DEVPKEY: CurrentLinkSpeed,
    // CurrentLinkWidth, MaxLinkSpeed, MaxLinkWidth respectively.
    super::link([9, 10, 11, 12].map(|pid| {
        let key = DEVPROPKEY {
            fmtid: GUID::from_u128(0x3ab22e31_8264_4b4e_9af5_a8d2d8e33e62),
            pid,
        };
        u8::try_from(number(devinst, key)?).ok().filter(|&x| x > 0)
    }))
}

pub(super) fn display_nodes() -> Vec<Node> {
    // GUID_DEVCLASS_DISPLAY from devguid.h
    let filter = w!("{4D36E968-E325-11CE-BFC1-08002BE10318}");
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    for _ in 0..3 {
        let mut len = 0;
        // SAFETY: the filter is NUL-terminated, and len is writable.
        if unsafe { CM_Get_Device_ID_List_SizeW(&mut len, filter, flags) } != CR_SUCCESS
            || !(1..=1_048_576).contains(&len)
        {
            break;
        }
        let mut ids = vec![0u16; len as usize];
        // SAFETY: windows-rs passes ids.len() as the WCHAR capacity.
        match unsafe { CM_Get_Device_ID_ListW(filter, &mut ids, flags) } {
            CR_BUFFER_SMALL => continue, // hot-plug between size and read
            CR_SUCCESS => {}
            _ => break,
        }
        return ids
            .split_inclusive(|&ch| ch == 0)
            .take_while(|id| id.len() > 1)
            .filter_map(|id| {
                let instance_id = String::from_utf16(id.strip_suffix(&[0])?).ok()?;
                if !instance_id.get(..4)?.eq_ignore_ascii_case(r"PCI\") {
                    return None;
                }
                let mut devinst = 0;
                // SAFETY: strip_suffix checked this slice includes its NUL.
                let status = unsafe {
                    CM_Locate_DevNodeW(&mut devinst, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL)
                };
                (status == CR_SUCCESS).then(|| Node {
                    devinst,
                    instance_id,
                    address: Address::from_node(devinst),
                })
            })
            .collect();
    }
    Vec::new()
}

fn find<'a>(
    nodes: &'a [Node],
    desc: &DXGI_ADAPTER_DESC1,
    address: Option<Address>,
) -> Option<&'a Node> {
    let id = format!(r"PCI\VEN_{:04X}&DEV_{:04X}&", desc.VendorId, desc.DeviceId);
    let subsystem = format!("SUBSYS_{:08X}", desc.SubSysId);
    let mut matching = nodes.iter().filter(|node| {
        let instance = node.instance_id.to_ascii_uppercase();
        instance.starts_with(&id)
            && (desc.SubSysId == 0
                || !instance.contains("SUBSYS_")
                || instance.contains(&subsystem))
            && address.zip(node.address).is_none_or(|(a, b)| a == b)
    });
    // Never use enumeration order to break a tie between identical boards.
    if let Some(address) = address {
        let mut exact = matching.clone().filter(|n| n.address == Some(address));
        if let Some(node) = exact.next() {
            return exact.next().is_none().then_some(node);
        }
    }
    let first = matching.next()?;
    matching.next().is_none().then_some(first)
}

fn property(node: u32, key: DEVPROPKEY, output: &mut [u16]) -> Option<(DEVPROPTYPE, usize)> {
    let mut kind = DEVPROPTYPE::default();
    let mut bytes = u32::try_from(size_of_val(output)).ok()?;
    // SAFETY: the property API accepts a byte buffer. The aligned UTF-16
    // allocation covers its stated byte count, and the call is synchronous.
    let status = unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            &key,
            &mut kind,
            Some(output.as_mut_ptr().cast()),
            &mut bytes,
            0,
        )
    };
    (status == CR_SUCCESS && bytes as usize <= size_of_val(output))
        .then_some((kind, bytes as usize))
}

fn number(node: u32, key: DEVPROPKEY) -> Option<u32> {
    let mut words = [0u16; 2];
    match property(node, key, &mut words)? {
        (DEVPROP_TYPE_UINT32, 4) | (DEVPROP_TYPE_UINT16, 2) | (DEVPROP_TYPE_BYTE, 1) => {
            Some(u32::from(words[0]) | (u32::from(words[1]) << 16))
        }
        _ => None,
    }
}

fn driver_version(node: u32) -> Option<String> {
    let mut buffer = [0u16; 256];
    let (DEVPROP_TYPE_STRING, n) = property(node, DEVPKEY_Device_DriverVersion, &mut buffer)?
    else {
        return None;
    };
    if !n.is_multiple_of(2) {
        return None;
    }
    let version = String::from_utf16(buffer[..n / 2].strip_suffix(&[0])?).ok()?;
    (!version.is_empty()).then_some(version)
}

fn driver_date(node: u32) -> Option<String> {
    let mut words = [0u16; 4];
    let (DEVPROP_TYPE_FILETIME, 8) = property(node, DEVPKEY_Device_DriverDate, &mut words)? else {
        return None;
    };
    let ticks = words
        .into_iter()
        .rev()
        .fold(0u64, |ticks, word| (ticks << 16) | u64::from(word));
    // FILETIME is in 100-ns units since 1601-01-01 UTC.
    if ticks == 0 {
        return None;
    }
    let seconds = (ticks / 10_000_000) as i64 - 11_644_473_600;
    Some(
        chrono::DateTime::from_timestamp_secs(seconds)?
            .date_naive()
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_endpoint_needs_a_verified_unique_address() {
        let mut nodes = [1, 2].map(|bus| Node {
            devinst: bus,
            address: Address::new(bus, 4, 1),
            instance_id: format!("display{bus}"),
        });
        assert!(unique_endpoint(&nodes, Some(&nodes[1]), false).is_none());
        assert_eq!(
            unique_endpoint(&nodes, Some(&nodes[1]), true)
                .unwrap()
                .bdf(),
            "02:04.1"
        );
        nodes[0].address = nodes[1].address;
        assert!(unique_endpoint(&nodes, Some(&nodes[1]), true).is_none());
    }

    #[test]
    fn duplicated_boards_require_an_unambiguous_address() {
        let desc = DXGI_ADAPTER_DESC1 {
            VendorId: 0x10de,
            DeviceId: 0x1313,
            SubSysId: 0x1234abcd,
            ..Default::default()
        };
        let nodes = [1, 3].map(|bus| Node {
            instance_id: format!(r"PCI\VEN_10de&DEV_1313&SUBSYS_1234ABCD&REV_01\{bus}"),
            devinst: bus,
            address: Address::new(bus, 0, 0),
        });
        assert!(find(&nodes, &desc, None).is_none());
        assert!(find(&nodes, &desc, Address::new(2, 0, 0)).is_none());
        assert_eq!(
            find(&nodes, &desc, Address::new(3, 0, 0)).unwrap().devinst,
            3
        );
        assert_eq!(find(&nodes[..1], &desc, None).unwrap().devinst, 1);
        assert!(Address::new(0, 0, 0).is_none());
        assert!(Address::new(2, 0, u32::MAX).is_none());
    }
}
