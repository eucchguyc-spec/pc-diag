use super::*;
use diag_model::DiagnosticTag;

fn problem(code: u32, id: &str) -> DeviceEntry {
    let mut e = DeviceEntry {
        instance_id: id.into(),
        friendly_name: "Device".into(),
        usb_detail: parse_usb_device_detail(id, "Device"),
        status: status(DN_HAS_PROBLEM, CM_PROB(code), "USB", false),
        ..Default::default()
    };
    apply_guidance(&mut e);
    e
}

#[test]
fn common_problem_codes_have_pinned_guidance_and_summary_tags() {
    let mut r = DevicesDriversReport::default();
    for (code, symbol, detail) in [
        (43, "CM_PROB_FAILED_POST_START", "descriptor"),
        (28, "CM_PROB_FAILED_INSTALL", "driver"),
        (10, "CM_PROB_FAILED_START", "start"),
        (31, "CM_PROB_FAILED_ADD", "drivers"),
        (39, "CM_PROB_DRIVER_FAILED_LOAD", "loaded"),
        (52, "CM_PROB_UNSIGNED_DRIVER", "signature"),
    ] {
        let id = if code == 43 {
            r"USB\VID_0000&PID_0002\5&1A2B3C4D&0&1".into()
        } else {
            format!(r"PCI\VEN_1234&DEV_5678\{code}")
        };
        let e = problem(code, &id);
        assert_eq!(
            e.status,
            DeviceHealthStatus::Problem {
                problem_code: code,
                code_name: symbol.into()
            }
        );
        assert!(e.spec_note.as_ref().unwrap().contains(detail));
        assert!(!e.causes.is_empty());
        assert!(e.check_location.as_ref().is_some_and(|s| !s.is_empty()));
        if code == 43 {
            assert!(e.usb_detail.as_ref().unwrap().is_descriptor_failed);
        }
        if code == 39 {
            assert!(e.causes.join(" ").contains("UpperFilters"));
        }
        r.devices.push(e);
    }
    r.summarize();
    assert_eq!(r.problem_device_count, 6);
    assert_eq!(r.missing_driver_count, 1);
    assert_eq!(r.usb_error_count, 1);
    for tag in [
        DiagnosticTag::DeviceProblemCode,
        DiagnosticTag::UsbErrorOrDisconnect,
        DiagnosticTag::MissingDeviceDriver,
    ] {
        assert!(r.tags.contains(&tag));
    }
    assert!(!lookup_cm_problem_guidance(43, false).spec.contains("USB"));
}

#[test]
fn software_containers_and_user_disabled_devices_are_not_failed_drivers() {
    use DeviceHealthStatus::*;
    assert_eq!(
        status(DN_HAS_PROBLEM, CM_PROB_DISABLED, "PCI", true),
        Disabled
    );
    assert_eq!(
        status(DN_STARTED, CM_PROB_FAILED_START, "PCI", true),
        Healthy
    );
    assert_eq!(
        status(Default::default(), CM_PROB(0), "SWD", false),
        Healthy
    );
    assert_eq!(
        status(DN_DRIVER_LOADED, CM_PROB(0), "PCI", true),
        NotStarted
    );
    assert_eq!(status(DN_NO_SHOW_IN_DM, CM_PROB(0), "ROOT", true), Healthy);
    assert_eq!(status(DN_HAS_PROBLEM, CM_PROB(0), "PCI", true), Unknown);
    assert_eq!(subsystem("Display", "PCI"), DeviceSubsystem::Display);
    assert_eq!(subsystem("net", "PCI"), DeviceSubsystem::Network);
    assert_eq!(subsystem("SCSIAdapter", "PCI"), DeviceSubsystem::Storage);
    assert_eq!(subsystem("HIDClass", "USB"), DeviceSubsystem::HumanInput);
}

#[test]
fn usb_ids_accept_true_hardware_tokens_and_localized_descriptor_failures() {
    let u = parse_usb_device_detail(r"USB\VID_046D&PID_c52b&MI_00\6&123&0&1", "Receiver").unwrap();
    assert_eq!(u.vid.as_deref(), Some("046D"));
    assert_eq!(u.pid.as_deref(), Some("C52B"));
    assert!(!u.is_descriptor_failed && !u.is_superspeed_capable_downgraded);
    assert!(u.reported_speed.is_none());
    assert!(
        parse_usb_device_detail(r"USB\ROOT_HUB30\VID_1234&PID_0002", "Hub")
            .unwrap()
            .vid
            .is_none()
    );
    assert!(parse_usb_device_detail(r"PCI\VEN_1234&DEV_0002\A", "Receiver").is_none());
    for name in [
        "Device Descriptor Request Failed",
        "未知的 USB 裝置 (裝置描述元要求失敗)",
        "设备描述符请求失败",
    ] {
        assert!(
            parse_usb_device_detail(r"USB\UNKNOWN\A", name)
                .unwrap()
                .is_descriptor_failed
        );
    }
}

#[test]
fn failed_status_keeps_identity_but_does_not_invent_problem_or_removal() {
    let raw = r"USB\VID_046D&PID_C52B\A"
        .encode_utf16()
        .chain([0, 0])
        .collect::<Vec<_>>();
    for err in [CR_ACCESS_DENIED, CR_NO_SUCH_DEVNODE] {
        let mut r = inventory(&raw, |_| Err(err));
        r.summarize();
        assert!(!r.inventory_complete);
        assert_eq!(r.total_devices, 1);
        assert_eq!(r.devices[0].status, DeviceHealthStatus::Unknown);
        assert_eq!(r.problem_device_count, 0);
        assert_eq!(r.usb_error_count, 0);
        assert!(!r.warnings.is_empty());
    }
}
