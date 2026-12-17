//! Join present GUID_DEVINTERFACE_DISK interfaces to CfgMgr32 devnodes by
//! STORAGE_DEVICE_NUMBER, never by enumeration order or a model-name match.
use std::collections::BTreeMap;
use std::io;
use std::mem::offset_of;

use diag_model::PcieLinkInfo;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Properties::{
    DEVPROP_TYPE_BYTE, DEVPROP_TYPE_UINT16, DEVPROP_TYPE_UINT32, DEVPROPTYPE,
};
use windows::Win32::Foundation::{DEVPROPKEY, ERROR_NO_MORE_ITEMS};
use windows::Win32::Storage::FileSystem::QueryDosDeviceW;
use windows::Win32::System::Ioctl::GUID_DEVINTERFACE_DISK;
use windows::core::{GUID, PCWSTR};

use super::decode::{dword, invalid};
use super::device::{Device, Request};

struct Interfaces(HDEVINFO);
impl Drop for Interfaces {
    fn drop(&mut self) {
        // SAFETY: owns the one successful SetupDiGetClassDevsW result. No
        // SP_DEVICE_INTERFACE_DATA pointer escapes enumeration.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

// SP_DEVICE_INTERFACE_DETAIL_DATA_W has a trailing variable-size WCHAR array.
// Give the API the full Unicode path capacity with the SDK field offsets.
#[repr(C)]
struct Detail {
    size: u32,
    path: [u16; 32768],
}

const _: () = {
    assert!(align_of::<Detail>() >= align_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>());
    assert!(offset_of!(Detail, path) == offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath));
};

impl Interfaces {
    fn disk(&self, iface: &SP_DEVICE_INTERFACE_DATA) -> io::Result<(u32, u32)> {
        let mut detail = Detail {
            size: size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32,
            path: [0; 32768],
        };
        let mut node = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        let mut used = 0;
        // SAFETY: matching set and interface. Both output structures have
        // valid cbSize fields and non-overlapping initialized aligned storage.
        unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                self.0,
                iface,
                Some((&raw mut detail).cast()),
                size_of::<Detail>() as u32,
                Some(&mut used),
                Some(&mut node),
            )?;
        }
        let path_bytes = (used as usize)
            .checked_sub(offset_of!(Detail, path))
            .ok_or_else(invalid)?;
        let path = detail.path.get(..path_bytes / 2).ok_or_else(invalid)?;
        let end = path.iter().position(|&ch| ch == 0).ok_or_else(invalid)?;
        let device = Device::interface(&path[..=end])?;
        let number = device.query(Request::Number)?;
        if dword(&number, 0)? != 7 {
            return Err(invalid());
        } // FILE_DEVICE_DISK
        Ok((dword(&number, 4)?, node.DevInst))
    }
}

fn nodes(disks: &mut BTreeMap<u32, Option<u32>>) -> io::Result<()> {
    // SAFETY: constant interface GUID, no enumerator or parent window. The
    // binding rejects invalid handles before transfer to the RAII wrapper.
    let set = Interfaces(unsafe {
        SetupDiGetClassDevsW(
            Some(&GUID_DEVINTERFACE_DISK),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )?
    });
    for index in 0..u32::MAX {
        let mut iface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: live device set, static GUID, writable correctly sized output.
        let next = unsafe {
            SetupDiEnumDeviceInterfaces(set.0, None, &GUID_DEVINTERFACE_DISK, index, &mut iface)
        };
        match next {
            Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => break,
            Err(e) => return Err(e.into()),
            Ok(()) => {
                if let Ok((number, node)) = set.disk(&iface) {
                    disks.insert(number, Some(node));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn disks() -> io::Result<BTreeMap<u32, Option<u32>>> {
    let mut disks = BTreeMap::new();
    let found = nodes(&mut disks);
    // A protected interface may still have a visible PhysicalDrive name. Add
    // those disks so the caller can report a per-disk permission warning.
    let mut names = vec![0u16; 65536];
    // SAFETY: no input name means enumerate. The binding passes a live
    // writable slice and its length in WCHARs; no retained pointer.
    let count = unsafe { QueryDosDeviceW(PCWSTR::null(), Some(&mut names)) };
    if count == 0 && disks.is_empty() {
        let err = io::Error::last_os_error();
        found?;
        return Err(err);
    }
    let returned = names.get(..count as usize).ok_or_else(invalid)?;
    for name in returned.split(|&c| c == 0) {
        if let Ok(name) = String::from_utf16(name)
            && let Some(index) = name
                .strip_prefix("PhysicalDrive")
                .and_then(|n| n.parse().ok())
        {
            disks.entry(index).or_insert(None);
        }
    }
    if disks.is_empty() {
        found?;
    }
    Ok(disks)
}

fn property(node: u32, pid: u32) -> Option<u8> {
    // shared/pciprop.h DEFINE_PCI_DEVICE_DEVPKEY. These keys are otherwise
    // grouped under Win32_NetworkManagement_WiFi in the generated bindings.
    let key = DEVPROPKEY {
        fmtid: GUID::from_u128(0x3ab22e31_8264_4b4e_9af5_a8d2d8e33e62),
        pid,
    };
    let mut kind = DEVPROPTYPE::default();
    let mut value = 0u32;
    let mut size = 4;
    // SAFETY: all out parameters are disjoint, properly aligned and writable,
    // value has exactly four bytes. Only validated unsigned results are used.
    let result = unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            &key,
            &mut kind,
            Some((&raw mut value).cast()),
            &mut size,
            0,
        )
    };
    if result != CR_SUCCESS
        || !matches!(
            (kind, size),
            (DEVPROP_TYPE_UINT32, 4) | (DEVPROP_TYPE_UINT16, 2) | (DEVPROP_TYPE_BYTE, 1)
        )
    {
        return None;
    }
    u8::try_from(value).ok().filter(|v| *v > 0)
}

fn link([current_gen, current_width, max_gen, max_width]: [Option<u8>; 4]) -> Option<PcieLinkInfo> {
    let short = |a: Option<u8>, b| a.zip(b).is_some_and(|(a, b)| a < b);
    let is_downgraded = short(current_gen, max_gen) || short(current_width, max_width);
    [current_gen, current_width, max_gen, max_width]
        .iter()
        .any(Option::is_some)
        .then_some(PcieLinkInfo {
            current_gen,
            current_width,
            max_gen,
            max_width,
            is_downgraded,
        })
}

pub(super) struct Controller {
    pub ids: Option<(u32, u32)>,
    pub link: Option<PcieLinkInfo>,
}

fn pci_ids(path: &str) -> Option<(u32, u32)> {
    let path = path.to_ascii_uppercase();
    let id = path.strip_prefix(r"PCI\")?.split('\\').next()?;
    let parse = |prefix| {
        let value = id.split('&').find_map(|field| field.strip_prefix(prefix))?;
        if value.len() != 4 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(value, 16).ok()
    };
    Some((parse("VEN_")?, parse("DEV_")?))
}

pub(super) fn pcie(mut node: u32) -> Option<Controller> {
    for _ in 0..32 {
        let mut id = [0u16; 256];
        // SAFETY: live fixed output slice, size passed in WCHARs, no retention.
        if unsafe { CM_Get_Device_IDW(node, &mut id, 0) } != CR_SUCCESS {
            return None;
        }
        if String::from_utf16_lossy(&id[..4]).eq_ignore_ascii_case(r"PCI\") {
            // Never substitute an upstream bridge if the controller has no data.
            let len = id.iter().position(|&v| v == 0).unwrap_or(id.len());
            return Some(Controller {
                ids: pci_ids(&String::from_utf16_lossy(&id[..len])),
                link: link([9, 10, 11, 12].map(|pid| property(node, pid))),
            });
        }
        let mut parent = 0;
        // SAFETY: parent is initialized, writable and lives through this call.
        if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS {
            return None;
        }
        node = parent;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_belong_to_the_controller_not_the_instance_suffix() {
        assert_eq!(
            pci_ids(r"PCI\VEN_15b7&DEV_5011&REV_01\2"),
            Some((0x15b7, 0x5011))
        );
        assert_eq!(pci_ids(r"PCI\VEN_15b7\DEV_5011"), None);
        assert_eq!(pci_ids(r"PCI\VEN_15b7&DEV_50110"), None);
    }

    #[test]
    fn link_compares_only_available_speed_and_width_pairs() {
        assert!(link([None; 4]).is_none());
        assert!(!link([None, Some(4), Some(5), None]).unwrap().is_downgraded);
        assert!(
            link([Some(3), Some(4), Some(4), Some(4)])
                .unwrap()
                .is_downgraded
        );
        assert!(
            link([Some(4), Some(2), Some(4), Some(4)])
                .unwrap()
                .is_downgraded
        );
    }
}
