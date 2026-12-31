//! Present-only device inventory. Only a successful, complete ID/status pass
//! is suitable as evidence that a previously observed device disappeared.
pub(crate) mod properties;
mod speed;
use super::guidance::lookup_cm_problem_guidance;
use diag_model::{
    DeviceEntry, DeviceHealthStatus, DeviceSubsystem, DevicesDriversReport, UsbDeviceDetail,
    usb_vid_pid,
};
use properties::{Services, string};
use std::{io, time::SystemTime};
use windows::{
    Win32::Devices::{DeviceAndDriverInstallation::*, Properties::*},
    core::HSTRING,
};

type CmResult<T> = Result<T, CONFIGRET>;
fn check(code: CONFIGRET) -> CmResult<()> {
    if code == CR_SUCCESS {
        Ok(())
    } else {
        Err(code)
    }
}

fn status(
    flags: CM_DEVNODE_STATUS_FLAGS,
    problem: CM_PROB,
    enumerator: &str,
    service: bool,
) -> DeviceHealthStatus {
    use DeviceHealthStatus::*;
    if flags.0 & DN_HAS_PROBLEM.0 != 0 {
        return match problem {
            CM_PROB_DISABLED => Disabled,
            CM_PROB(0) => Unknown,
            code => Problem {
                problem_code: code.0,
                code_name: crate::system::devices::problem_symbol(code).into(),
            },
        };
    }
    if flags.0 & DN_STARTED.0 != 0 {
        return Healthy;
    }
    // No functional driver is needed for many virtual and container nodes.
    // DN_STARTED alone is not a reliable indication of device failure.
    let hardware = matches!(enumerator, "PCI" | "USB" | "USBSTOR" | "HDAUDIO" | "SCSI");
    if flags.0 & (DN_PRIVATE_PROBLEM.0 | DN_WILL_BE_REMOVED.0 | DN_NEED_RESTART.0) != 0
        || (hardware
            && service
            && flags.0 & DN_DRIVER_LOADED.0 != 0
            && flags.0 & DN_NO_SHOW_IN_DM.0 == 0)
    {
        return NotStarted;
    }
    Healthy
}

fn subsystem(class: &str, enumerator: &str) -> DeviceSubsystem {
    use DeviceSubsystem::*;
    match class.to_ascii_uppercase().as_str() {
        "USB" | "USBDEVICE" => Usb,
        "MONITOR" | "DISPLAY" => Display,
        "DISKDRIVE" | "CDROM" | "HDC" | "SCSIADAPTER" | "STORAGEVOLUME" | "VOLUME"
        | "VOLUMESNAPSHOT" | "FLOPPYDISK" | "STORAGECONTROLLERS" => Storage,
        "NET" | "NETCLIENT" | "NETSERVICE" | "NETTRANS" | "BLUETOOTH" => Network,
        "MEDIA" | "AUDIOENDPOINT" | "AUDIOSOFTWARECOMPONENTS" | "SOUND" => Audio,
        "HIDCLASS" | "KEYBOARD" | "MOUSE" => HumanInput,
        "SYSTEM" | "PROCESSOR" | "COMPUTER" | "FIRMWARE" | "SECURITYDEVICES" => ChipsetSystem,
        _ => match enumerator {
            "USB" => Usb,
            "USBSTOR" | "SCSI" | "STORAGE" | "IDE" => Storage,
            "HID" => HumanInput,
            "HDAUDIO" | "INTELAUDIO" => Audio,
            "PCI" | "ACPI" => ChipsetSystem,
            _ => Other,
        },
    }
}

pub fn parse_usb_device_detail(instance_id: &str, name: &str) -> Option<UsbDeviceDetail> {
    let enumerator = instance_id.split_once('\\')?.0;
    // HID devices can also use Bluetooth or I²C. A VID/PID alone does not
    // establish a USB transport for a non-USB bus.
    if !["USB", "USBSTOR", "USBPRINT"]
        .iter()
        .any(|e| enumerator.eq_ignore_ascii_case(e))
    {
        return None;
    }
    let (vid, pid) = usb_vid_pid(instance_id).unzip();
    let id_component = instance_id.split('\\').nth(1).unwrap_or_default();
    let is_descriptor_failed = (vid.as_deref() == Some("0000") && pid.as_deref() == Some("0002"))
        || id_component.eq_ignore_ascii_case("DEVICE_DESCRIPTOR_FAILURE")
        || name
            .to_ascii_lowercase()
            .contains("device descriptor request failed")
        || [
            "裝置描述元要求失敗",
            "裝置描述元請求失敗",
            "设备描述符请求失败",
        ]
        .iter()
        .any(|s| name.contains(s));
    Some(UsbDeviceDetail {
        vid,
        pid,
        is_descriptor_failed,
        ..Default::default()
    })
}

fn apply_guidance(device: &mut DeviceEntry) {
    if matches!(
        device.status,
        DeviceHealthStatus::Disabled | DeviceHealthStatus::Unknown
    ) {
        return;
    }
    let (spec, causes, check): (&str, &[&str], &str) = if let Some(code) = device.problem_code() {
        let guide = lookup_cm_problem_guidance(code, device.is_usb());
        (guide.spec, guide.causes, guide.check)
    } else if device
        .usb_detail
        .as_ref()
        .is_some_and(|u| u.is_descriptor_failed)
    {
        let guide = lookup_cm_problem_guidance(43, true);
        (guide.spec, guide.causes, guide.check)
    } else if device
        .usb_detail
        .as_ref()
        .is_some_and(|u| u.is_superspeed_capable_downgraded)
    {
        (
            "SuperSpeed-capable device operating below SuperSpeed",
            &["USB 2.0 連接埠或 Hub", "線材或轉接器缺少 SuperSpeed 接點"],
            "用已知支援 SuperSpeed 的線材直連主板 USB 3.x 埠，重新核對連接速度。",
        )
    } else if device.status == DeviceHealthStatus::NotStarted {
        let guide = lookup_cm_problem_guidance(0, device.is_usb());
        (guide.spec, guide.causes, guide.check)
    } else {
        return;
    };
    device.spec_note = Some(spec.into());
    device.causes = causes.iter().map(|s| (*s).to_string()).collect();
    device.check_location = Some(check.into());
}

fn locate(id: &str) -> CmResult<u32> {
    if id.is_empty() || id.contains('\0') {
        return Err(CR_INVALID_DEVICE_ID);
    }
    let mut node = 0;
    // SAFETY: normal mode requires a present local node, output is writable.
    check(unsafe { CM_Locate_DevNodeW(&mut node, &HSTRING::from(id), CM_LOCATE_DEVNODE_NORMAL) })?;
    Ok(node)
}

fn read_node(
    node: u32,
    id: &str,
    services: &mut Services,
    hubs: &mut speed::Hubs,
) -> CmResult<DeviceEntry> {
    let mut flags = CM_DEVNODE_STATUS_FLAGS::default();
    let mut problem = CM_PROB::default();
    // SAFETY: local devinst from CM_Locate_DevNodeW, disjoint SDK outputs.
    check(unsafe { CM_Get_DevNode_Status(&mut flags, &mut problem, node, 0) })?;
    let friendly_name = string(node, DEVPKEY_Device_FriendlyName)
        .or_else(|| string(node, DEVPKEY_Device_DeviceDesc))
        .unwrap_or_else(|| id.to_owned());
    let manufacturer = string(node, DEVPKEY_Device_Manufacturer);
    let class_name = string(node, DEVPKEY_Device_Class).unwrap_or_default();
    let enumerator = string(node, DEVPKEY_Device_EnumeratorName)
        .unwrap_or_else(|| id.split('\\').next().unwrap_or_default().to_owned())
        .to_ascii_uppercase();
    let driver_service = string(node, DEVPKEY_Device_Service);
    let driver_inf = string(node, DEVPKEY_Device_DriverInfPath);
    let is_signed = properties::signature(node, driver_inf.as_deref());
    let driver_binary_path = driver_service.as_deref().and_then(|s| services.lookup(s));
    let mut usb_detail = parse_usb_device_detail(id, &friendly_name);
    if let Some(usb) = &mut usb_detail
        && !usb.is_descriptor_failed
    {
        hubs.enrich(node, id, usb);
    }
    let entry = DeviceEntry {
        instance_id: id.into(),
        friendly_name,
        manufacturer,
        subsystem: subsystem(&class_name, &enumerator),
        class_name,
        status: status(flags, problem, &enumerator, driver_service.is_some()),
        driver_service,
        driver_inf,
        driver_binary_path,
        usb_detail,
        is_signed,
        driver_date: properties::driver_date(node),
        driver_version: string(node, DEVPKEY_Device_DriverVersion),
        driver_provider: string(node, DEVPKEY_Device_DriverProvider),
        ..Default::default()
    };
    Ok(entry)
}

fn inventory(
    ids: &[u16],
    mut scan: impl FnMut(&str) -> CmResult<DeviceEntry>,
) -> DevicesDriversReport {
    let mut report = DevicesDriversReport::default();
    let mut warned = std::collections::BTreeSet::new();
    for raw in ids.split(|&u| u == 0).take_while(|s| !s.is_empty()) {
        let Ok(id) = String::from_utf16(raw) else {
            report.inventory_complete = false;
            warned.insert("PnP:InvalidDeviceId".to_owned());
            continue;
        };
        let entry = match scan(&id) {
            Ok(entry) => entry,
            Err(code) => {
                report.inventory_complete = false;
                warned.insert(format!("PnP:Status:CONFIGRET=0x{:X}", code.0));
                // Retain listed identity, without inventing a device start
                // failure or using this incomplete sample for disappearance.
                DeviceEntry {
                    friendly_name: id.clone(),
                    usb_detail: parse_usb_device_detail(&id, ""),
                    instance_id: id,
                    status: DeviceHealthStatus::Unknown,
                    ..Default::default()
                }
            }
        };
        if entry.status == DeviceHealthStatus::Unknown {
            report.inventory_complete = false;
        }
        report.devices.push(entry);
    }
    report.warnings.extend(warned);
    report.collected_at_utc = SystemTime::now().into();
    report
}

pub fn enumerate_devices_and_drivers() -> io::Result<DevicesDriversReport> {
    let ids = properties::present_ids().map_err(|c| {
        io::Error::new(
            if c == CR_ACCESS_DENIED {
                io::ErrorKind::PermissionDenied
            } else {
                io::ErrorKind::Other
            },
            format!("CM_Get_Device_ID_List:CONFIGRET=0x{:X}", c.0),
        )
    })?;
    let mut services = Services::default();
    let mut hubs = speed::Hubs::default();
    let mut report = inventory(&ids, |id| {
        read_node(locate(id)?, id, &mut services, &mut hubs)
    });
    hubs.resolve_companions(&mut report.devices);
    for device in &mut report.devices {
        apply_guidance(device);
    }
    report.summarize();
    Ok(report)
}

#[cfg(test)]
mod tests;
