//! Deterministic display-only fixtures. Neither mode registers a callback.
use crate::{devices::View, state::State};
use diag_model::{
    DeviceEntry, DeviceHealthStatus as Status, DeviceLiveDelta, DeviceSubsystem as Sub,
    DevicesDriversReport as Report, SystemSnapshot, UsbDeviceDetail, UsbEventAnomaly,
};
use std::{sync::Arc, time::SystemTime};

pub(super) fn fixture(state: &mut State, index: usize, recorded: bool) {
    let report = if recorded {
        match diag_core::load_devices_preview() {
            Ok(mut r) => {
                r.auto_refresh_enabled = false;
                r.live_delta = None;
                r
            }
            Err(e) => {
                state.devices.fail(e.to_string());
                return;
            }
        }
    } else {
        example()
    };
    let mut snapshot = SystemSnapshot::new(report.collected_at_utc, 7, None);
    snapshot.devices_drivers = Some(report.clone());
    state.snapshot = Some(Arc::new(snapshot));
    let (mode, q) = match index {
        1 => (View::Usb, ""),
        2 => (View::Drivers, ""),
        3 => (View::Problems, "Code 43"),
        _ => (View::All, ""),
    };
    state.devices.preview(report, mode, q, recorded);
}

fn example() -> Report {
    let now = SystemTime::now().into();
    let a = r"USB\VID_0000&PID_0002\5&1A2B3C4D&0&1";
    let b = r"USB\VID_046D&PID_C52B\5&AA3E&0&2";
    let mut devices = vec![];
    for (id, name, sub, class, driver, provider, version) in [
        (
            a,
            "Unknown USB Device (Device Descriptor Request Failed)",
            Sub::Usb,
            "USB",
            "USBHUB3",
            "Microsoft",
            "10.0.26100.1",
        ),
        (
            b,
            "USB Receiver",
            Sub::Usb,
            "USB",
            "USBCCGP",
            "Microsoft",
            "10.0.26100.1",
        ),
        (
            r"PCI\VEN_8086&DEV_7AE8\3&01",
            "PCI Data Acquisition Controller",
            Sub::ChipsetSystem,
            "System",
            "",
            "",
            "",
        ),
        (
            r"USB\VID_1234&PID_0278\002",
            "Portable SSD",
            Sub::Storage,
            "DiskDrive",
            "UASPStor",
            "Microsoft",
            "10.0.26100.1",
        ),
        (
            r"USB\VID_AB12&PID_CD34\103",
            "USB Audio Interface",
            Sub::Audio,
            "Media",
            "usbaudio2",
            "Microsoft",
            "10.0.26100.1",
        ),
        (
            r"USB\VID_1234&PID_0E16\1",
            "USB 3.2 Hub",
            Sub::Usb,
            "USB",
            "USBHUB3",
            "Microsoft",
            "10.0.26100.1",
        ),
        (
            r"USB\VID_1038&PID_1109\02",
            "USB Keyboard",
            Sub::HumanInput,
            "HIDClass",
            "HidUsb",
            "Microsoft",
            "10.0.26100.1",
        ),
        (
            r"PCI\VEN_10DE&DEV_2803\3&AB",
            "NVIDIA GeForce RTX 4060 Ti",
            Sub::Display,
            "Display",
            "nvlddmkm",
            "NVIDIA",
            "32.0.15.9001",
        ),
        (
            r"PCI\VEN_8086&DEV_4321\3&02",
            "NVMe Controller",
            Sub::Storage,
            "SCSIAdapter",
            "stornvme",
            "Microsoft",
            "10.0.26100.1",
        ),
        (
            r"PCI\VEN_8086&DEV_1902\4&32",
            "Ethernet Controller",
            Sub::Network,
            "Net",
            "e2fexpress",
            "Intel",
            "2.1.4.3",
        ),
    ] {
        let usb_detail = diag_model::usb_vid_pid(id).map(|(vid, pid)| UsbDeviceDetail {
            vid: Some(vid),
            pid: Some(pid),
            is_descriptor_failed: id == a,
            has_disconnect_storm: id == b,
            recent_disconnect_count: if id == b { 4 } else { 0 },
            reported_speed: (id != a).then(|| {
                if name == "Portable SSD" || name.contains("Hub") {
                    "SuperSpeed (USB 3.x)".into()
                } else {
                    "High-Speed (USB 2.0)".into()
                }
            }),
            ..Default::default()
        });
        let mut d = DeviceEntry {
            instance_id: id.into(),
            friendly_name: name.into(),
            subsystem: sub,
            class_name: class.into(),
            usb_detail,
            status: Status::Healthy,
            ..Default::default()
        };
        if !driver.is_empty() {
            d.driver_inf = Some(format!("{}.inf", driver.to_lowercase()));
            d.driver_service = Some(driver.into());
            d.driver_binary_path = Some(format!(r"System32\drivers\{driver}.sys"));
            d.driver_provider = Some(provider.into());
            d.driver_version = Some(version.into());
            d.driver_date = Some("2025-08-12".into());
            d.is_signed = Some(true);
        } else {
            d.status = Status::Problem {
                problem_code: 28,
                code_name: "CM_PROB_FAILED_INSTALL".into(),
            };
            d.spec_note = Some("No compatible driver installed for device".into());
            d.causes = vec!["缺少晶片組或裝置驅動程式".into()];
            d.check_location = Some("核對 VEN/DEV，安裝相應的原廠驅動程式。".into());
        }
        if id == a {
            d.status = Status::Problem {
                problem_code: 43,
                code_name: "CM_PROB_FAILED_POST_START".into(),
            };
            d.spec_note =
                Some("USB device descriptor request failed or hardware reported failure".into());
            d.causes = vec![
                "USB 線材接觸或供電不穩".into(),
                "裝置主控或主機板 xHCI 埠異常".into(),
            ];
            d.check_location =
                Some("移除 Hub，改用主板後方原生 USB 埠及已知正常的線材單獨測試。".into());
        }
        devices.push(d);
    }
    let mut r = Report {
        collected_at_utc: now,
        devices,
        live_delta: Some(DeviceLiveDelta {
            triggered_at_utc: now,
            newly_problem_ids: vec![a.into()],
            newly_connected_ids: vec![a.into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    for (id, kind, ch, num, key) in [
        (
            a,
            "UsbDescriptorFailed",
            "Microsoft-Windows-Kernel-PnP/Configuration",
            411,
            Some(778),
        ),
        (b, "UsbDisconnectStorm", "Live", 0, None),
        (b, "UsbPortReset", "System", 122, Some(981)),
        (b, "DriverLoadFailed219", "System", 219, Some(9810)),
    ] {
        r.recent_usb_events.push(UsbEventAnomaly {
            kind: kind.into(),
            device_instance_id: Some(id.into()),
            channel: ch.into(),
            event_id: num,
            event_record_id: key,
            timestamp_utc: now
                - std::time::Duration::from_secs(r.recent_usb_events.len() as u64 * 33),
            occurrences: if key.is_none() { 4 } else { 1 },
            ..Default::default()
        });
    }
    r.summarize();
    r
}
