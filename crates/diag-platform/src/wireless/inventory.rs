//! Setup classes without DIGCF_PRESENT retain disconnected controllers. USB is
//! also visited as a bus so a failing unclassified descriptor isn't lost.
use super::{lan, power};
use crate::devices::{driver_date, dword, is_present, parse_usb_device_detail, string};
use diag_model::{
    LanAdapterInfo, UsbAnomalyDevice, WirelessAdapterInfo as Adapter,
    WirelessDiagnosticsReport as Report,
};
use std::collections::{BTreeMap, BTreeSet};
use windows::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::*},
        Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS},
        System::Registry::{HKEY, KEY_QUERY_VALUE, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW},
    },
    core::{HSTRING, PCWSTR, w},
};

struct Set(HDEVINFO);
impl Drop for Set {
    fn drop(&mut self) {
        // SAFETY: each successfully opened set is owned by exactly one guard.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: borrowed query handles never outlive this owned registry key.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}
impl Key {
    fn text(&self, name: PCWSTR) -> Option<String> {
        let mut units = [0u16; 64];
        let mut n = size_of_val(&units) as u32;
        // SAFETY: bounded bytes, aligned to UTF-16, only REG_SZ accepted.
        let status = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR::null(),
                name,
                RRF_RT_REG_SZ,
                None,
                Some(units.as_mut_ptr().cast()),
                Some(&mut n),
            )
        };
        if status != ERROR_SUCCESS || !n.is_multiple_of(2) {
            return None;
        }
        let data = units.get(..n as usize / 2)?;
        String::from_utf16(data.strip_suffix(&[0])?).ok()
    }
    fn number(&self, name: PCWSTR) -> Option<u32> {
        power::dword(self.0, PCWSTR::null(), name).or_else(|| {
            let text = self.text(name)?;
            let text = text.trim();
            if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
                u32::from_str_radix(hex, 16).ok()
            } else {
                text.parse().ok()
            }
        })
    }
}

struct Node<'a> {
    set: &'a Set,
    info: SP_DEVINFO_DATA,
}
impl Node<'_> {
    fn key(&self, kind: u32) -> Option<Key> {
        // SAFETY: this info belongs to the held set, global scope needs no
        // hardware profile. Only read access to an existing key is requested.
        unsafe {
            SetupDiOpenDevRegKey(
                self.set.0,
                &self.info,
                DICS_FLAG_GLOBAL.0,
                0,
                kind,
                KEY_QUERY_VALUE.0,
            )
        }
        .ok()
        .map(Key)
    }
    fn power_flags(&self, driver: Option<&Key>) -> Option<u32> {
        driver
            .and_then(|k| k.number(w!("PnPCapabilities")))
            .or_else(|| self.key(DIREG_DEV)?.number(w!("PnPCapabilities")))
    }
    fn id(&self) -> Option<String> {
        let mut units = [0u16; MAX_DEVICE_ID_LEN as usize];
        // SAFETY: caller owns the set and the SDK derives capacity from the slice.
        unsafe { SetupDiGetDeviceInstanceIdW(self.set.0, &self.info, Some(&mut units), None) }
            .ok()?;
        from_id_buf(&units)
    }
}

fn from_id_buf(data: &[u16]) -> Option<String> {
    let n = data.iter().position(|&v| v == 0)?;
    if n == 0 {
        return None;
    }
    String::from_utf16(&data[..n]).ok()
}

fn presence(code: Option<u32>, present: Option<bool>) -> Option<(bool, u32)> {
    match (code, present) {
        (Some(45), _) | (None | Some(0), Some(false)) => Some((false, 45)),
        // Preserve a previously recorded failure if the phantom still has
        // one. The presence flag keeps this out of live Code 43 alerts.
        (Some(c), Some(false)) => Some((false, c)),
        (Some(c), Some(true)) => Some((true, c)),
        _ => None,
    }
}

fn status(node: u32, id: &str) -> Option<(bool, u32)> {
    let mut state = CM_DEVNODE_STATUS_FLAGS::default();
    let mut problem = CM_PROB::default();
    // SAFETY: local devinst from our set, two independent writable SDK fields.
    let result = unsafe { CM_Get_DevNode_Status(&mut state, &mut problem, node, 0) };
    let code = if result == CR_SUCCESS {
        Some(problem.0)
    } else {
        dword(node, DEVPKEY_Device_ProblemCode)
    };
    let present = is_present(node).or_else(|| {
        let mut live = 0;
        // SAFETY: NORMAL only resolves present nodes, never creates a missing one.
        match unsafe { CM_Locate_DevNodeW(&mut live, &HSTRING::from(id), CM_LOCATE_DEVNODE_NORMAL) }
        {
            CR_SUCCESS => Some(true),
            CR_NO_SUCH_DEVNODE => Some(false),
            _ => None,
        }
    });
    presence(code, present)
}

fn root_hub(mut node: u32) -> Option<String> {
    for _ in 0..32 {
        let mut parent = 0;
        // SAFETY: node is a local device handle. No pointer to the devnode is retained.
        if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS || parent == node {
            return None;
        }
        let mut buffer = [0u16; MAX_DEVICE_ID_LEN as usize];
        // SAFETY: writable ID buffer with capacity derived from the slice.
        if unsafe { CM_Get_Device_IDW(parent, &mut buffer, 0) } != CR_SUCCESS {
            return None;
        }
        let id = from_id_buf(&buffer)?.to_ascii_uppercase();
        if id.starts_with(r"USB\ROOT_HUB") {
            return Some(id);
        }
        node = parent;
    }
    None
}

fn identifiers(id: &str) -> (Option<String>, Option<String>) {
    let hw = id.split('\\').nth(1).unwrap_or_default();
    let part = |prefix: &str| {
        hw.split('&')
            .find_map(|p| p.strip_prefix(prefix))
            .filter(|token| token.len() == 4 && token.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned)
    };
    match id.split('\\').next().unwrap_or_default() {
        "PCI" | "SD" => (part("VEN_"), part("DEV_")),
        "USB" => (part("VID_"), part("PID_")),
        _ => (None, None),
    }
}

fn vendor(vid: Option<&str>, name: &str) -> &'static str {
    match vid {
        Some("8086" | "8087") => "Intel",
        Some("0E8D" | "14C3" | "1814") => "MediaTek",
        Some("0BDA" | "10EC") => "Realtek",
        Some("0CF3" | "168C" | "17CB") => "Qualcomm / Atheros",
        Some("0A5C" | "14E4") => "Broadcom",
        _ => {
            let upper = name.to_ascii_uppercase();
            [
                "Intel", "MediaTek", "Realtek", "Qualcomm", "Atheros", "Broadcom", "Ralink",
            ]
            .into_iter()
            .find(|s| upper.contains(&s.to_ascii_uppercase()))
            .unwrap_or("Unknown")
        }
    }
}

fn hardware(id: &str) -> bool {
    matches!(
        id.split('\\').next(),
        Some("PCI" | "USB" | "ACPI" | "SD" | "SDIO" | "UART" | "I2C" | "UCM" | "ACPI_HAL")
    )
}

fn wifi(id: &str, description: &str, service: &str, wireless_medium: bool) -> bool {
    let text = description.to_ascii_uppercase();
    if !hardware(id)
        || [
            "VIRTUAL",
            "WI-FI DIRECT",
            "HYPER-V",
            "VPN",
            "TUNNEL",
            "WIRED ETHERNET",
            "BLUETOOTH",
            "WWAN",
            "WIRELESS WAN",
            "MOBILE BROADBAND",
            "虛擬",
            "虚拟",
        ]
        .iter()
        .any(|w| text.contains(w))
    {
        return false;
    }
    let svc = service.to_ascii_lowercase();
    wireless_medium
        || [
            "WI-FI", "WI FI", "WIFI", "WIRELESS", "802.11", "WLAN", "無線", "无线",
        ]
        .iter()
        .any(|w| text.contains(w))
        || [
            "netwtw", "rtwlane", "rtwlanu", "mtkwl", "qcwlan", "athw", "bcmwl",
        ]
        .iter()
        .any(|s| svc.starts_with(s))
}

fn bluetooth(id: &str, service: &str, description: &str) -> bool {
    let name = description.to_ascii_uppercase();
    hardware(id)
        && !["ENUMERATOR", "VIRTUAL", "列舉程式", "枚举器"]
            .iter()
            .any(|w| name.contains(w))
        && (service.to_ascii_lowercase().starts_with("bth")
            || name.contains("BLUETOOTH")
            || name.contains("藍牙")
            || name.contains("蓝牙")
            || id.starts_with(r"USB\VID_"))
}

fn usb_problem(id: &str, name: &str, code: u32, present: bool) -> Option<UsbAnomalyDevice> {
    if code == 0 || (!present && code == 45) {
        return None;
    }
    let (vid, pid) = identifiers(id);
    let upper = name.to_ascii_uppercase();
    let descriptor_failure = parse_usb_device_detail(id, name)
        .is_some_and(|d| d.is_descriptor_failed)
        || ["DESCRIPTOR", "描述元", "描述符"]
            .iter()
            .any(|w| upper.contains(w));
    let suspected_bt_channel = descriptor_failure
        || matches!(
            vid.as_deref(),
            Some("8086" | "8087" | "0E8D" | "13D3" | "0BDA" | "0CF3" | "0489" | "0A5C")
        )
        || UsbAnomalyDevice::unknown_name(name);
    Some(UsbAnomalyDevice {
        instance_id: id.into(),
        name: name.into(),
        is_present: present,
        cm_prob_code: code,
        vid,
        pid,
        suspected_bt_channel,
        descriptor_failure,
    })
}

#[derive(Default)]
struct Scan {
    full: bool,
    seen: BTreeSet<String>,
    settings: Vec<(String, Option<u32>)>,
    roots: BTreeSet<String>,
    hubs: BTreeMap<String, Option<u32>>,
}

impl Scan {
    fn visit(&mut self, report: &mut Report, node: &Node<'_>) -> Option<()> {
        let id = node.id()?;
        let key = id.to_ascii_uppercase();
        if !self.seen.insert(key.clone()) {
            return Some(());
        }
        let class = node.info.ClassGuid;
        let dev = node.info.DevInst;
        let net = class == GUID_DEVCLASS_NET;
        let bt = class == GUID_DEVCLASS_BLUETOOTH;
        if (net || bt) && !hardware(&key) {
            return Some(());
        }
        let (present, code) = status(dev, &id)?;
        if self.full && present && key.starts_with(r"USB\ROOT_HUB") {
            self.hubs
                .insert(key.clone(), node.power_flags(node.key(DIREG_DRV).as_ref()));
        }
        if !net && !bt && (code == 0 || !present && code == 45) {
            return Some(());
        }
        let desc = string(dev, DEVPKEY_Device_DeviceDesc);
        let friendly = string(dev, DEVPKEY_Device_FriendlyName);
        let name = friendly.as_ref().or(desc.as_ref()).unwrap_or(&id);
        let description = format!("{} {}", name, desc.as_deref().unwrap_or_default());
        let bus = key.split('\\').next().unwrap_or_default();
        if (bus == "USB" || class == GUID_DEVCLASS_USB)
            && let Some(problem) = usb_problem(&key, name, code, present)
        {
            if self.full
                && present
                && problem.suspected_bt_channel
                && let Some(root) = root_hub(dev)
            {
                self.roots.insert(root);
            }
            report.usb_anomalies.push(problem);
        }
        if !net && !bt {
            return Some(());
        }
        let service = string(dev, DEVPKEY_Device_Service).unwrap_or_default();
        let driver = node.key(DIREG_DRV);
        let wireless_medium = driver.as_ref().is_some_and(|k| {
            k.number(w!("*IfType")) == Some(71)
                || matches!(k.number(w!("*PhysicalMediaType")), Some(1 | 9))
        });
        if net && !wifi(&key, &description, &service, wireless_medium) {
            let (vid, pid) = identifiers(&key);
            let guid = driver.as_ref().and_then(|k| k.text(w!("NetCfgInstanceId")));
            let ethernet = driver.as_ref().is_some_and(|k| {
                k.number(w!("*IfType")) == Some(6) || k.number(w!("*PhysicalMediaType")) == Some(14)
            });
            let base = LanAdapterInfo {
                instance_id: id.clone(),
                name: name.clone(),
                is_present: present,
                cm_prob_code: code,
                ..Default::default()
            };
            if !wireless_medium
                && let Some(mut a) = lan::adapter(
                    base,
                    guid.as_deref(),
                    ethernet,
                    &description,
                    &service,
                    vid.as_deref(),
                    pid.as_deref(),
                )
            {
                if self.full {
                    a.driver_provider = string(dev, DEVPKEY_Device_DriverProvider);
                    a.driver_version = string(dev, DEVPKEY_Device_DriverVersion);
                    a.driver_date = driver_date(dev);
                    if a.online() {
                        // DIREG_DRV is this node's exact Class\{NET}\XXXX key,
                        // opened with KEY_QUERY_VALUE only, including USB adapters.
                        let switches = [
                            w!("EEE"),
                            w!("*EEE"),
                            w!("EEELinkAdvertisement"),
                            w!("EnableGreenEthernet"),
                            w!("GigaLite"),
                            w!("PowerSavingMode"),
                        ]
                        .map(|k| driver.as_ref().and_then(|d| d.number(k)));
                        let (eee, items) =
                            power::lan(name, switches, node.power_flags(driver.as_ref()));
                        a.eee_enabled = eee;
                        report.power_audit.extend(items);
                    }
                }
                report.lan_adapters.push(a);
                return Some(());
            }
            if desc.is_none() && friendly.is_none() && service.is_empty() && present {
                return None;
            }
            return Some(());
        }
        if bt && !bluetooth(&key, &service, &description) {
            if desc.is_none() && friendly.is_none() && service.is_empty() && present {
                return None;
            }
            return Some(());
        }
        if self.full && present {
            self.settings
                .push((name.clone(), node.power_flags(driver.as_ref())));
            if bus == "USB"
                && let Some(root) = root_hub(dev)
            {
                self.roots.insert(root);
            }
        }
        let (vid, pid) = identifiers(&key);
        let mut entry = Adapter {
            instance_id: id.clone(),
            name: name.clone(),
            status: if !present {
                "Ghost".into()
            } else if code != 0 {
                format!("Code {code}")
            } else {
                "Present".into()
            },
            is_present: present,
            cm_prob_code: code,
            chip_vendor: vendor(vid.as_deref(), &description).into(),
            vid,
            pid,
            interface_type: bus.into(),
            interface_guid: if net {
                driver.as_ref().and_then(|k| k.text(w!("NetCfgInstanceId")))
            } else {
                None
            },
            radio_state: "Unknown".into(),
            link_state: "Unknown".into(),
            ..Default::default()
        };
        if self.full {
            entry.driver_provider = string(dev, DEVPKEY_Device_DriverProvider);
            entry.driver_version = string(dev, DEVPKEY_Device_DriverVersion);
            entry.driver_date = driver_date(dev);
        }
        if net {
            report.wifi_adapters.push(entry);
        } else {
            entry.bthserv_status.clone_from(&report.bthserv_status);
            entry
                .bthserv_start_type
                .clone_from(&report.bthserv_start_type);
            report.bluetooth_adapters.push(entry);
        }
        Some(())
    }
    fn class(
        &mut self,
        report: &mut Report,
        class: Option<&windows::core::GUID>,
    ) -> Result<usize, String> {
        // Omitting DIGCF_PRESENT also includes offline devices. Querying USB as
        // an enumerator catches unclassified nodes whose descriptor never loaded.
        let (filter, flags) = if class.is_some() {
            (PCWSTR::null(), SETUP_DI_GET_CLASS_DEVS_FLAGS(0))
        } else {
            (w!("USB"), DIGCF_ALLCLASSES)
        };
        // SAFETY: pointers are borrowed for the call; no UI parent is supplied.
        let set = Set(unsafe {
            SetupDiGetClassDevsW(class.map(std::ptr::from_ref), filter, None, flags)
        }
        .map_err(|e| format!("0x{:08X}", e.code().0))?);
        let mut unreadable = 0;
        for i in 0..u32::MAX {
            let mut info = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: live local set, exact structure size and a writable output.
            match unsafe { SetupDiEnumDeviceInfo(set.0, i, &mut info) } {
                Ok(()) => {
                    if self.visit(report, &Node { set: &set, info }).is_none() {
                        unreadable += 1;
                    }
                }
                Err(err) if err.code() == ERROR_NO_MORE_ITEMS.to_hresult() => {
                    return Ok(unreadable);
                }
                Err(err) => return Err(format!("0x{:08X}", err.code().0)),
            }
        }
        Err("TooManyDevices".into())
    }
}

pub(super) fn scan(report: &mut Report, full: bool) -> Vec<(String, Option<u32>)> {
    let mut scan = Scan {
        full,
        ..Default::default()
    };
    report.inventory_available = true;
    for (label, class) in [
        ("Net", Some(&GUID_DEVCLASS_NET)),
        ("Bluetooth", Some(&GUID_DEVCLASS_BLUETOOTH)),
        ("USB", Some(&GUID_DEVCLASS_USB)),
        ("USB bus", None),
    ] {
        let reason = match scan.class(report, class) {
            Ok(0) => {
                if label == "Net" {
                    report.lan_inventory_available = true;
                }
                continue;
            }
            Ok(count) => format!("{count} 個節點無法判讀"),
            Err(err) => err,
        };
        report.inventory_available = false;
        report
            .warnings
            .push(format!("{label} 裝置盤點未完整 · {reason}"));
    }
    for (idx, id) in scan.roots.iter().enumerate() {
        scan.settings.push((
            format!("USB Root Hub #{}", idx + 1),
            scan.hubs.get(id).copied().flatten(),
        ));
    }
    for adapters in [&mut report.wifi_adapters, &mut report.bluetooth_adapters] {
        adapters.sort_by(|a, b| {
            b.is_present
                .cmp(&a.is_present)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.instance_id.cmp(&b.instance_id))
        });
    }
    report.lan_adapters.sort_by(|a, b| {
        b.is_present
            .cmp(&a.is_present)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.instance_id.cmp(&b.instance_id))
    });
    report.usb_anomalies.sort_by_key(|p| {
        (
            !p.descriptor_failure,
            p.cm_prob_code != 43,
            !p.suspected_bt_channel,
        )
    });
    scan.settings
}

/// One-time power evidence for the exact route chosen by the ping engine.
/// Do not enumerate USB, Bluetooth, event logs or the power plan here.
pub fn lan_eee_enabled(luid: u64) -> Option<bool> {
    if luid == 0 {
        return None;
    }
    let mut scan = Scan {
        full: true,
        ..Default::default()
    };
    let mut report = Report::default();
    scan.class(&mut report, Some(&GUID_DEVCLASS_NET)).ok()?;
    let mut found = report
        .lan_adapters
        .iter()
        .filter(|a| a.interface_luid == luid && a.online());
    let value = found.next()?.eee_enabled?;
    found.next().is_none().then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exclude_virtual_network_and_child_bluetooth_nodes() {
        assert!(wifi(
            r"PCI\VEN_8086&DEV_51F0\X",
            "Intel Wi-Fi 6E",
            "",
            false
        ));
        assert!(wifi(r"USB\VID_0BDA&PID_1234\X", "介面卡", "rtwlanu", false));
        assert!(!wifi(
            r"ROOT\NET\1",
            "Microsoft Wi-Fi Direct Virtual Adapter",
            "",
            true
        ));
        assert!(!wifi(r"PCI\VEN_10EC&DEV_8125\X", "Ethernet", "", false));
        assert!(!bluetooth(
            r"BTHENUM\DEV_ABC\1",
            "BTHUSB",
            "Bluetooth Mouse"
        ));
        assert!(!bluetooth(r"BTHLE\DEV_ABC\2", "", "Bluetooth LE Headset"));
        assert!(bluetooth(
            r"USB\VID_8087&PID_1234\A",
            "ibtusb",
            "Intel Wireless Bluetooth"
        ));
    }
    #[test]
    fn offline_devices_and_unreadable_properties_are_distinct() {
        assert_eq!(presence(None, Some(false)), Some((false, 45)));
        assert_eq!(presence(Some(43), Some(false)), Some((false, 43)));
        assert!(
            !usb_problem(r"USB\VID_8087&PID_0001\A", "Old controller", 43, false)
                .unwrap()
                .suspect_43()
        );
        assert_eq!(presence(Some(43), Some(true)), Some((true, 43)));
        assert_eq!(presence(None, None), None);
    }
    #[test]
    fn descriptor_failures_and_combo_module_vids_are_suspected_not_confirmed() {
        for vid in [
            "8086", "8087", "0E8D", "13D3", "0BDA", "0CF3", "0489", "0A5C",
        ] {
            let id = format!(r"USB\VID_{vid}&PID_0001\A");
            assert!(
                usb_problem(&id, "USB Device", 10, true)
                    .unwrap()
                    .suspected_bt_channel
            );
        }
        assert!(
            usb_problem(r"USB\VID_0000&PID_0002\A", "未知裝置", 43, true)
                .unwrap()
                .suspect_43()
        );
        assert!(
            usb_problem(
                r"USB\DEVICE_DESCRIPTOR_FAILURE\A",
                "Unknown USB Device",
                43,
                true
            )
            .unwrap()
            .suspect_43()
        );
        assert!(
            !usb_problem(r"USB\VID_1234&PID_8087\A", "External storage", 43, true)
                .unwrap()
                .suspected_bt_channel
        );
        assert!(usb_problem(r"USB\VID_8087&PID_0001\A", "Old device", 45, false).is_none());
        assert_eq!(
            identifiers(r"PCI\VEN_14C3&DEV_0616\1"),
            (Some("14C3".into()), Some("0616".into()))
        );
    }
}
