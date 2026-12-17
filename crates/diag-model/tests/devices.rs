use diag_model::*;
use serde_json::{from_str, from_value, to_value};

#[test]
fn legacy_json_is_still_loadable_and_has_no_devices_delta() {
    let old:SystemSnapshot=from_str(r#"{"schema_version":1,"captured_at_utc":"2026-12-17T00:00:00Z","lookback_days":7,"events":null}"#).unwrap();
    assert!(old.devices_drivers.is_none());
    assert!(to_value(&old).unwrap().get("devices_drivers").is_none());
    let mut now = old.clone();
    let report: DevicesDriversReport = from_str("{}").unwrap();
    assert!(report.auto_refresh_enabled);
    now.devices_drivers = Some(report);
    let diff = SnapshotDiff::between(&old, &now);
    assert!(diff.devices_changes.is_none());
    assert!(to_value(&diff).unwrap().get("devices_changes").is_none());
    assert_eq!(
        from_value::<SnapshotDiff>(to_value(&diff).unwrap()).unwrap(),
        diff
    );
    assert_eq!(
        from_value::<SystemSnapshot>(to_value(&now).unwrap()).unwrap(),
        now
    );
}

#[test]
fn usb_identity_rejects_partial_and_spoofed_tokens() {
    for id in [
        r"USB\VID_046D&PID_C52B\ABC",
        r"usb\vid_046d&pid_c52b&mi_01\5&123&0",
    ] {
        assert_eq!(usb_vid_pid(id), Some(("046D".into(), "C52B".into())));
    }
    for id in [
        r"USB\VID_046&PID_C52B\A",
        r"USB\VID_046D&PID_Z52B\A",
        r"USB\VID_046D&PID_C52B0",
        r"USB\UNKNOWN\VID_046D&PID_C52B",
        r"PCI\VID_046D&PID_C52B\A",
    ] {
        assert!(usb_vid_pid(id).is_none(), "{id}");
    }
}

#[test]
fn summary_separates_manual_disable_warnings_and_current_problem_codes() {
    let healthy = DeviceEntry {
        friendly_name: "Display".into(),
        subsystem: DeviceSubsystem::Display,
        status: DeviceHealthStatus::Healthy,
        ..Default::default()
    };
    let mut storm = DeviceEntry {
        instance_id: r"USB\VID_046D&PID_C52B\ABC".into(),
        friendly_name: "Mouse".into(),
        usb_detail: Some(UsbDeviceDetail {
            recent_disconnect_count: 4,
            ..Default::default()
        }),
        ..healthy.clone()
    };
    assert!(!storm.usb_error());
    storm.usb_detail.as_mut().unwrap().has_disconnect_storm = true;
    let missing = DeviceEntry {
        friendly_name: "Unknown".into(),
        status: DeviceHealthStatus::Problem {
            problem_code: 28,
            code_name: "CM_PROB_FAILED_INSTALL".into(),
        },
        ..Default::default()
    };
    let mut bad = missing.clone();
    bad.instance_id = r"USB\VID_0000&PID_0002\B".into();
    bad.status = DeviceHealthStatus::Problem {
        problem_code: 43,
        code_name: "CM_PROB_FAILED_POST_START".into(),
    };
    bad.usb_detail = Some(UsbDeviceDetail {
        is_descriptor_failed: true,
        ..Default::default()
    });
    bad.driver_binary_path = Some(r"System32\drivers\USBXHCI.SYS".into());
    assert!(
        bad.matches_query("code 43")
            && bad.matches_query("vid_0000")
            && bad.matches_query("xhci.sys")
    );
    assert_eq!(bad.driver_file(), Some("USBXHCI.SYS"));
    let disabled = DeviceEntry {
        status: DeviceHealthStatus::Disabled,
        ..Default::default()
    };
    let mut report = DevicesDriversReport {
        devices: vec![disabled, healthy, storm, missing, bad],
        ..Default::default()
    };
    report.summarize();
    assert_eq!(
        (
            report.total_devices,
            report.problem_device_count,
            report.missing_driver_count
        ),
        (5, 2, 1)
    );
    assert_eq!((report.usb_device_count, report.usb_error_count), (2, 2));
    assert!(report.devices[..2].iter().all(DeviceEntry::is_problem));
    assert_eq!(report.devices[2].friendly_name, "Mouse");
    assert!(!report.devices[4].is_abnormal());
    for tag in [
        DiagnosticTag::MissingDeviceDriver,
        DiagnosticTag::DeviceProblemCode,
        DiagnosticTag::UsbErrorOrDisconnect,
    ] {
        assert!(report.tags.contains(&tag));
    }
    let before = report.clone();
    report.summarize();
    assert_eq!(report, before);
}
