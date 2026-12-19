use super::*;
use std::collections::BTreeSet;

fn params(pairs: &[(&str, &str)]) -> Fields {
    pairs
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect()
}

#[test]
fn both_locales_have_distinct_codes_and_manual_style() {
    let mut unique = BTreeSet::new();
    for (zh, en) in definitions(false).zip(definitions(true)) {
        assert!(unique.insert(zh.code), "duplicate code {}", zh.code);
        assert_eq!(
            (zh.code, zh.symbol, zh.category),
            (en.code, en.symbol, en.category)
        );
        assert_eq!(zh.causes.len(), en.causes.len(), "{}", zh.code);
        assert_eq!(
            zh.check_locations.len(),
            en.check_locations.len(),
            "{}",
            zh.code
        );
        for (english, row) in [(false, zh), (true, en)] {
            assert_eq!(lookup_localized(row.code, english), [row]);
            if !row.is_normal_activity {
                assert!((2..=4).contains(&row.causes.len()), "{}", row.code);
                assert!((2..=4).contains(&row.check_locations.len()), "{}", row.code);
            }
            for phrase in [row.code, row.symbol, row.subsystem, row.spec]
                .into_iter()
                .chain(row.param_spec)
                .chain(row.causes.iter().copied())
                .chain(row.check_locations.iter().copied())
            {
                assert!(!phrase.trim().is_empty(), "{}", row.code);
                let lower = phrase.to_ascii_lowercase();
                for banned in [
                    "請您",
                    "您可以",
                    "這可能是因為",
                    "建議您",
                    "如果問題仍然存在",
                    "please try",
                    "you may want to",
                    "we recommend",
                    "you should consider",
                ] {
                    assert!(!lower.contains(banned), "{}: {phrase}", row.code);
                }
            }
        }
    }
    assert!(unique.len() >= 200);
    assert_ne!(
        lookup("VAN9003")[0].spec,
        lookup_localized("VAN9003", true)[0].spec
    );
}

#[test]
fn required_kernel_device_and_vanguard_coverage() {
    assert!(kernel::STOP.len() >= 40);
    for code in "0A 1A 1E 24 3B 4E 50 7A 7B 7E 7F 9F C2 C5 D1 EF F4 101 10E 113 116 119 124 133 139 13A 154 19C 1D8".split_whitespace() {
        assert_eq!(lookup(&format!("0x{code}"))[0].category, CodeCategory::BugCheck);
    }
    for code in ["141", "117", "193", "144", "1A8", "1B8", "1CC"] {
        assert_eq!(lookup(code)[0].category, CodeCategory::LiveKernelEvent);
    }
    for code in ["c0000005", "c000009a", "c0000185", "c000000e", "c0000409"] {
        assert_eq!(lookup(code)[0].category, CodeCategory::NtStatus);
    }
    for id in [
        1, 3, 10, 12, 14, 18, 19, 21, 22, 24, 28, 29, 31, 32, 37, 39, 43, 45, 47, 52, 54,
    ] {
        assert_eq!(
            lookup(&format!("CM_PROB {id}"))[0].category,
            CodeCategory::DeviceProblem
        );
    }
    for code in [
        "VAN 9001", "VAN9003", "van9005", "Van1067", "van -81", "-81",
    ] {
        let row = lookup(code)[0];
        assert_eq!(row.category, CodeCategory::Vanguard);
        assert!(!row.is_normal_activity);
    }
}

#[test]
fn umdf_timing_reference_distinguishes_retry_from_result() {
    for en in [true, false] {
        for code in [
            "UMDF 10118",
            "Microsoft-Windows-DriverFrameworks-UserMode 10118",
            "10118",
        ] {
            let result = lookup_localized(code, en);
            assert_eq!(result.len(), 1, "{code}");
            assert!(result[0].is_normal_activity && result[0].spec.contains("SCM"));
        }
        let p = lookup_localized("Kernel-PnP 219", en)[0];
        assert!(!p.is_normal_activity && p.spec.contains("10118"));
        for code in ["0xC0000365", "3221226341", "STATUS_FAILED_DRIVER_ENTRY"] {
            assert_eq!(
                lookup_localized(code, en)[0].category,
                CodeCategory::NtStatus
            );
        }
    }
}

#[test]
fn incompatible_software_is_not_a_memory_integrity_error() {
    for english in [false, true] {
        let result = lookup_localized("VAN: INCOMPATIBLE SOFTWARE", english);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].category, CodeCategory::Vanguard);
        assert_ne!(result, lookup_localized("VAN: RESTRICTION: 5", english));
        assert_eq!(
            result,
            lookup_localized("van incompatible software", english)
        );
        assert!(!result[0].spec.contains("PawnIO"));
    }
}

#[test]
fn van_restriction_five_is_distinct_from_bare_numbers_and_van9005() {
    for english in [false, true] {
        let restriction = lookup_localized("VAN: RESTRICTION: 5", english);
        assert_eq!(restriction.len(), 1);
        let r = restriction[0];
        assert_eq!(r.category, CodeCategory::Vanguard);
        assert!(r.spec.contains("HVCI"));
        assert!(!r.is_normal_activity);
        for text in [
            "van restriction 5",
            " VAN:Restriction:5 ",
            "VAN RESTRICTION 005",
            "vanrestriction5",
        ] {
            assert_eq!(lookup_localized(text, english), restriction, "{text}");
        }
        for text in [
            "5",
            "05",
            "CM_PROB 5",
            "VAN 5",
            "VAN005",
            "VAN: RESTRICTION: 9005",
        ] {
            assert!(
                lookup_localized(text, english)
                    .iter()
                    .all(|row| row.category != CodeCategory::Vanguard),
                "{text}"
            );
        }
        let vbs = lookup_localized("van 9005", english);
        assert_eq!(vbs[0].code, "VAN9005");
        assert!(vbs[0].spec.contains("TPM 2.0") && vbs[0].spec.contains("UEFI"));
        assert_ne!(vbs[0].check_locations, r.check_locations);
    }
}

#[test]
fn aliases_numbers_case_and_provider_boundaries() {
    for (expected, queries) in [
        (
            "LKE 0x141",
            &[
                "141",
                "0x141",
                "LKE 141",
                "LiveKernelEvent 000141",
                "lke 0X0141",
            ][..],
        ),
        (
            "0x00000116",
            &["116", "0x00000116", "Bsod 116", "video_tdr_failure"],
        ),
        (
            "CM_PROB 43",
            &[
                "43",
                "CM_PROB 043",
                "cm_prob 0x2B",
                "CM_PROB_FAILED_POST_START",
            ],
        ),
        ("VAN9003", &["VAN9003", "Van 09003", " van 9003 "]),
        (
            "KP41",
            &[
                "kp 041",
                "Kernel-Power 41",
                "Microsoft-Windows-Kernel-Power 41",
            ],
        ),
        ("User32 1074", &["User32 01074", "reasoncode"]),
        ("WHEA 17", &["Microsoft-Windows-WHEA-Logger 017", "whea17"]),
        ("SCM 7045", &["SCM 7045", "Service Control Manager 7045"]),
        (
            "AppError 1000",
            &["Application Error 1000", "AppError 1000"],
        ),
    ] {
        for q in queries {
            assert_eq!(lookup(q)[0].code, expected, "{q}");
        }
    }
    assert_eq!(lookup("24")[0].code, "CM_PROB 24");
    assert_eq!(lookup("00000024")[0].code, "0x00000024");
    assert!(lookup("Kernel-General 12")[0].is_normal_activity);
    assert!(!lookup("WindowsUpdateClient 20")[0].is_normal_activity);
    for key in [
        "",
        "_",
        "0xDEADBEEF",
        "microsoft-windows",
        "whea41",
        "1😃00000000000000000000",
        &"a".repeat(257),
    ] {
        assert!(lookup(key).is_empty(), "{key}");
    }
}

#[test]
fn kernel_power_branches_and_absent_fields() {
    let loss = decode_kp41(0, 0, false)[0];
    let held = decode_kp41(0, 5, false)[0];
    let crash = decode_kp41(0x116, 0, true);
    assert_eq!(loss.symbol, "SuddenPowerLoss");
    assert_eq!(held.symbol, "ForcedPowerOff");
    assert_ne!(loss.causes, held.causes);
    assert_ne!(loss.check_locations, held.check_locations);
    assert_eq!(crash[0].symbol, "BSOD");
    assert_eq!(crash[1].symbol, "SleepInProgress");
    assert_eq!(crash[2].symbol, "VIDEO_TDR_FAILURE");
    let kp = |pairs: &[(&str, &str)]| decode_dynamic("KP41", &params(pairs), false);
    assert!(kp(&[("p1", "0")]).is_empty());
    assert!(kp(&[("PowerButtonTimestamp", "12")]).is_empty());
    assert_eq!(kp(&[("p1", "0x0"), ("p2", "0x5")]), [held]);
    assert_eq!(
        kp(&[("BugcheckCode", "278"), ("SleepInProgress", "true")]),
        crash
    );
    assert_eq!(
        kp(&[("BugcheckCode", "0"), ("PowerButtonTimestamp", "0")]),
        [loss]
    );
}

#[test]
fn whea_source_changes_evidence_and_inspection_path() {
    let mca = decode_whea_124_p1(0);
    let pcie = decode_whea_124_p1(4);
    assert_ne!(mca.causes, pcie.causes);
    assert_ne!(mca.check_locations, pcie.check_locations);
    assert_eq!(
        decode_dynamic("124", &params(&[("p1", "0x4")]), false),
        [pcie]
    );
    assert_eq!(
        decode_dynamic("0x124", &params(&[("BugcheckParameter1", "0")]), false),
        [mca]
    );
    assert_eq!(decode_whea_124_p1(5).symbol, "Generic");
    assert_eq!(decode_whea_124_p1(7).symbol, "BOOT");
    assert_eq!(decode_whea_124_p1(0xffff).symbol, "Other source");
}

#[test]
fn restart_fields_do_not_masquerade_as_stop_parameters() {
    let args = params(&[("p1", "0x124"), ("p2", "0"), ("p3", "0")]);
    let rows = decode_dynamic("KP41", &args, true);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].symbol, "WHEA_UNCORRECTABLE_ERROR");
    let event = params(&[("BugcheckCode", "292"), ("BugcheckParameter1", "0x4")]);
    assert_eq!(
        decode_dynamic("KP41", &event, true)[2].symbol,
        "PCI Express"
    );
    let wer = params(&[("param1", "0x124 (0x4, 0, 0, 0)"), ("P1", "0x4")]);
    assert_eq!(
        decode_dynamic("0x124", &wer, false),
        [decode_whea_124_p1(4)]
    );
}

#[test]
fn shutdown_reason_uses_flag_major_and_minor_independently() {
    let os = decode_shutdown_reason(0x8002_0003);
    assert!(os.planned);
    assert_eq!((os.major, os.minor), (2, 3));
    assert_eq!(os.major_symbol, "SHTDN_REASON_MAJOR_OPERATINGSYSTEM");
    assert_eq!(os.minor_symbol, "SHTDN_REASON_MINOR_UPGRADE");
    assert!(!decode_shutdown_reason(0x0004_0010).planned);
    assert_eq!(
        decode_shutdown_reason(0x0004_0010).major_symbol,
        "SHTDN_REASON_MAJOR_APPLICATION"
    );
    assert_eq!(
        decode_shutdown_reason(0x0001_0010).major_symbol,
        "SHTDN_REASON_MAJOR_HARDWARE"
    );
    for (minor, end) in [
        (0x10, "SERVICEPACK"),
        (0x11, "HOTFIX"),
        (0x12, "SECURITYFIX"),
        (0x20, "TERMSRV"),
        (0x22, "DC_DEMOTION"),
        (0xff, "NONE"),
    ] {
        assert_eq!(
            decode_shutdown_reason(0x8002_0000 | minor).minor_symbol,
            format!("SHTDN_REASON_MINOR_{end}")
        );
    }
    assert_eq!(decode_shutdown_reason(0xabcd).minor_symbol, "Unknown");
    let parts = decode_dynamic("User32 1074", &params(&[("Param4", "0x80020003")]), true);
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[2].symbol, os.minor_symbol);
}

#[test]
fn mask_bits_zero_unknown_and_invalid_inputs() {
    let flags = decode_nvme_critical_warning(0x1f);
    assert_eq!(flags.len(), 5);
    for (i, r) in flags.iter().enumerate() {
        assert_eq!(decode_nvme_critical_warning(1 << i), [*r]);
        assert!(!r.is_normal_activity);
    }
    assert_eq!(decode_nvme_critical_warning(0)[0].code, "NVMe OK");
    assert_eq!(decode_nvme_critical_warning(0x81)[1].code, "NVMe Unknown");
    assert_eq!(decode_nvml_throttle(0)[0].code, "NVML None");
    assert_eq!(decode_nvml_throttle(0x7ff).len(), 11);
    assert_eq!(decode_nvml_throttle(1 << 63)[0].code, "NVML Unknown");
    assert_eq!(
        decode_dynamic("NVMe", &params(&[("CriticalWarning", "31")]), false),
        flags
    );
    assert!(decode_dynamic("CriticalWarning", &params(&[("mask", "0x100")]), false).is_empty());
    assert!(decode_dynamic("NVML", &params(&[("p1", "no value")]), false).is_empty());
    assert_eq!(
        decode_dynamic("ThrottleReasons", &params(&[("p1", "0x40")]), false),
        decode_nvml_throttle(64)
    );
}

#[test]
fn named_fields_boot_and_sign_extended_status_codes() {
    for (raw, symbol) in [
        ("0", "ColdBoot"),
        ("0x1", "FastStartup"),
        ("2", "HibernateResume"),
        ("5", "Unknown"),
    ] {
        assert_eq!(
            decode_dynamic("Kernel-Boot 27", &params(&[("BootType", raw)]), false)[0].symbol,
            symbol
        );
    }
    for (code, key, raw) in [
        ("0x116", "p3", "0xffffffffc0000005"),
        ("AppError 1000", "ExceptionCode", "0XC0000005"),
        ("0x3B", "P1", "c0000005"),
        ("7a", "p2", "0xC0000005"),
    ] {
        assert_eq!(
            decode_dynamic(code, &params(&[(key, raw)]), true),
            lookup_localized("c0000005", true)
        );
    }
    assert!(decode_dynamic("0x116", &params(&[("P3", "0x11111111c0000005")]), true).is_empty());
}
