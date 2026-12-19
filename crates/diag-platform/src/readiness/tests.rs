//! Offline fixtures. No real device, library, service or token queries.
use super::*;
use OverallReadiness::{NotReady, Ready, ReadyWithWarnings};

fn service(start: &'static str) -> Service {
    service_in_state(start, "Running")
}

fn service_in_state(start: &'static str, state: &'static str) -> Service {
    Service::Present {
        state: Ok(state),
        start: Ok(start),
    }
}

fn runtime(vgk: Service, vgc: Service) -> ValorantRuntimeEvidence {
    ValorantRuntimeEvidence {
        vanguard: services::vanguard_state(&vgk, &vgc),
        ..Default::default()
    }
}

fn baseline() -> Evidence {
    Evidence {
        os: Ok(Os {
            major: 10,
            build: 22631,
            workstation: true,
            arch: "x64",
        }),
        uefi: Ok(true),
        layout: Ok(Layout::Gpt),
        secure_boot: Ok(Some(true)),
        efi: None,
        tpm: Ok(Tpm::V20),
        ci: Ok(CI_ENABLED | HVCI),
        debugger: Ok(false),
        dma: Ok(true),
        runtime: runtime(service("System"), service("Automatic")),
    }
}

fn evaluate_fixture(e: &Evidence) -> ValorantReadinessReport {
    let report = evaluate(
        e,
        &PlatformFlags {
            vbs_status: "Running".into(),
            hvci_memory_integrity: Some(true),
            ..Default::default()
        },
    );
    assert_eq!(report.checks.len(), 10);
    assert_eq!(report.runtime.as_ref(), Some(&e.runtime));
    assert_eq!(report.vanguard_services, e.runtime.vanguard);
    let mut ids = std::collections::HashSet::new();
    let mut tags = Vec::new();
    for c in &report.checks {
        assert!(ids.insert(&c.id));
        assert!(!c.label.trim().is_empty() && !c.observed_value.trim().is_empty());
        if matches!(c.status, Fail | Warn) {
            let location = c
                .check_location
                .as_deref()
                .expect("missing check location")
                .to_lowercase();
            assert!(!location.trim().is_empty());
            for phrase in [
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
                assert!(!location.contains(phrase), "{location}");
            }
        } else {
            assert_eq!(c.check_location, None);
            assert_eq!(c.tag, None);
            assert_eq!(c.related_code, None);
        }
        if let Some(tag) = c.tag {
            tags.push(tag);
        }
    }
    assert_eq!(report.tags, tags);
    assert_eq!(
        report.blocker_count,
        report.checks.iter().filter(|c| c.status == Fail).count()
    );
    assert_eq!(
        report.warning_count,
        report.checks.iter().filter(|c| c.status == Warn).count()
    );
    report
}

fn item<'a>(r: &'a ValorantReadinessReport, id: &str) -> &'a Item {
    r.checks.iter().find(|c| c.id == id).unwrap()
}

fn single(e: &Evidence, id: &str, status: Status, tag: Option<Tag>, code: Option<&str>) {
    let r = evaluate_fixture(e);
    let c = item(&r, id);
    assert_eq!(
        (c.status, c.tag, c.related_code.as_deref()),
        (status, tag, code)
    );
    let expected = match status {
        Fail => (NotReady, 1, 0),
        Warn => (ReadyWithWarnings, 0, 1),
        _ => (Ready, 0, 0),
    };
    assert_eq!((r.overall, r.blocker_count, r.warning_count), expected);
}

#[test]
fn uefi_gpt_full_ready_dma_is_always_informational() {
    for dma in [
        Ok(true),
        Ok(false),
        Err("Unsupported".into()),
        Err("Unavailable".into()),
    ] {
        let r = evaluate_fixture(&Evidence { dma, ..baseline() });
        assert!(
            r.checks
                .iter()
                .filter(|c| c.id != "dma")
                .all(|c| c.status == Pass)
        );
        assert_eq!(item(&r, "dma").status, Info);
        assert_eq!(item(&r, "firmware_gpt").observed_value, "UEFI / GPT");
        assert_eq!(r.overall, Ready);
        assert!(r.tags.is_empty());
    }
}

#[test]
fn os_architecture_product_and_build_cutoffs() {
    let mut e = baseline();
    for (build, arch, workstation, status) in [
        (19040, "x64", true, Fail),
        (19041, "x64", true, Pass),
        (22000, "x86", true, Fail),
        (22000, "x64", true, Pass),
        (26100, "x64", false, Fail),
        (22631, "ARM64", true, Pass),
    ] {
        e.os = Ok(Os {
            major: 10,
            build,
            arch,
            workstation,
        });
        single(&e, "os", status, None, None);
    }
}

#[test]
fn legacy_or_mbr_blocks_unreadable_disk_does_not() {
    for (uefi, layout) in [
        (Ok(false), Ok(Layout::Gpt)),
        (Ok(true), Ok(Layout::Mbr)),
        (Ok(false), Err("Unavailable".into())),
        (Err("Unavailable".into()), Ok(Layout::Raw)),
    ] {
        single(
            &Evidence {
                uefi,
                layout,
                ..baseline()
            },
            "firmware_gpt",
            Fail,
            Some(Tag::LegacyBootMode),
            None,
        );
    }
    single(
        &Evidence {
            layout: Err("Unavailable 0x80070005".into()),
            ..baseline()
        },
        "firmware_gpt",
        Warn,
        None,
        None,
    );
}

#[test]
fn secure_boot_checks_both_sources_without_equating_failure_to_off() {
    for (secure_boot, efi) in [
        (Ok(None), None),
        (Ok(Some(false)), None),
        (Ok(Some(true)), Some(Ok(false))),
        (Ok(Some(false)), Some(Ok(true))),
    ] {
        single(
            &Evidence {
                secure_boot,
                efi,
                ..baseline()
            },
            "secure_boot",
            Fail,
            Some(Tag::SecureBootOff),
            Some("VAN9003"),
        );
    }
    let e = Evidence {
        efi: Some(Err("Unavailable 0x80070522".into())),
        ..baseline()
    };
    single(&e, "secure_boot", Pass, None, None);
    assert!(
        item(&evaluate_fixture(&e), "secure_boot")
            .observed_value
            .contains("80070522")
    );
    single(
        &Evidence {
            secure_boot: Err("Unavailable registry".into()),
            ..e
        },
        "secure_boot",
        Warn,
        None,
        None,
    );
}

#[test]
fn tpm12_missing_or_disabled_blocks_unavailable_api_warns() {
    for tpm in [Tpm::V12, Tpm::Missing, Tpm::ServiceDisabled] {
        single(
            &Evidence {
                tpm: Ok(tpm),
                ..baseline()
            },
            "tpm",
            Fail,
            Some(Tag::Tpm20Missing),
            Some("VAN9001"),
        );
    }
    single(
        &Evidence {
            tpm: Err("Unavailable tbs.dll".into()),
            ..baseline()
        },
        "tpm",
        Warn,
        None,
        None,
    );
}

#[test]
fn hvci_runtime_wins_over_configuration_and_only_warns_on_windows_11() {
    let mut e = Evidence {
        ci: Ok(CI_ENABLED),
        ..baseline()
    };
    single(
        &e,
        "hvci",
        Warn,
        Some(Tag::HvciOff),
        Some("VAN: RESTRICTION: 5"),
    );
    let report = evaluate_fixture(&e);
    let observed = &item(&report, "hvci").observed_value;
    assert!(
        observed.contains("Off")
            && observed.contains("VBS Running")
            && !observed.contains("Platform Enabled")
    );
    e.os.as_mut().unwrap().build = 21999;
    single(&e, "hvci", Info, None, None);
    e.os.as_mut().unwrap().build = 22000;
    single(
        &e,
        "hvci",
        Warn,
        Some(Tag::HvciOff),
        Some("VAN: RESTRICTION: 5"),
    );
}

#[test]
fn all_ci_bit_combinations_and_both_debugger_signals() {
    assert_eq!((CI_ENABLED, TEST_SIGN, CI_DEBUG, HVCI), (1, 2, 0x80, 0x400));
    for flags in 0u32..32 {
        let ci = (flags & 3) | ((flags & 4) << 5) | ((flags & 8) << 7);
        let debugger = flags & 16 != 0;
        let r = evaluate_fixture(&Evidence {
            ci: Ok(ci),
            debugger: Ok(debugger),
            ..baseline()
        });
        let dse = ci & 1 == 0;
        let test = ci & 2 != 0;
        let debug = ci & 0x80 != 0 || debugger;
        let hvci_off = ci & 0x400 == 0;
        assert_eq!(item(&r, "dse").status == Fail, dse);
        assert_eq!(item(&r, "dse").tag, dse.then_some(Tag::DseOff));
        assert_eq!(
            item(&r, "test_signing").tag,
            test.then_some(Tag::TestSigningOn)
        );
        assert_eq!(
            item(&r, "kernel_debug").tag,
            debug.then_some(Tag::KernelDebugOn)
        );
        assert_eq!(
            r.blocker_count,
            dse as usize + test as usize + debug as usize
        );
        assert_eq!(r.warning_count, hvci_off as usize);
        assert_eq!(
            r.overall,
            if dse || test || debug {
                NotReady
            } else if hvci_off {
                ReadyWithWarnings
            } else {
                Ready
            }
        );
    }
}

#[test]
fn unknown_integrity_never_hides_positive_debug_signal() {
    let mut e = Evidence {
        ci: Err("Unsupported".into()),
        debugger: Ok(true),
        ..baseline()
    };
    let r = evaluate_fixture(&e);
    assert_eq!((r.blocker_count, r.warning_count), (1, 3));
    assert_eq!(r.tags, [Tag::KernelDebugOn]);
    e.debugger = Err("Unavailable".into());
    e.ci = Ok(HVCI | CI_ENABLED | CI_DEBUG);
    single(&e, "kernel_debug", Fail, Some(Tag::KernelDebugOn), None);
    e.ci = Ok(HVCI | CI_ENABLED);
    single(&e, "kernel_debug", Warn, None, None);
}

#[test]
fn missing_vanguard_is_info_partial_or_unreadable_warns() {
    let mut e = Evidence {
        runtime: runtime(Service::Missing, Service::Missing),
        ..baseline()
    };
    single(&e, "vanguard", Info, None, None);
    let r = evaluate_fixture(&e);
    assert!(!r.vanguard_services.installed);
    assert_eq!(item(&r, "vanguard").observed_value, "Not Installed");
    e.runtime = runtime(service("Boot"), Service::Missing);
    single(&e, "vanguard", Warn, None, None);
    assert!(evaluate_fixture(&e).vanguard_services.installed);
    e.runtime = runtime(
        service("Boot"),
        Service::Present {
            state: Ok("Running"),
            start: Err("Unavailable".into()),
        },
    );
    single(&e, "vanguard", Warn, None, None);
    let v = evaluate_fixture(&e).vanguard_services;
    assert_eq!(v.vgc_status, "Running");
    assert_eq!(v.vgc_start_type, "Unavailable");
    assert!(v.installed);
}

#[test]
fn vanguard_status_is_distinct_from_service_registration_and_start_mode() {
    for (vgk, vgc, expected) in [
        (service("Boot"), service("Manual"), Pass),
        (service("Boot"), service_in_state("Manual", "Stopped"), Info),
        (
            service_in_state("Manual", "Stopped"),
            service_in_state("Manual", "Stopped"),
            Info,
        ),
        (
            service_in_state("Boot", "Stopped"),
            service("Automatic"),
            Warn,
        ),
        (
            service("Boot"),
            service_in_state("Automatic", "Stopped"),
            Warn,
        ),
        (
            service("Boot"),
            service_in_state("Automatic", "Paused"),
            Warn,
        ),
        (
            service("Boot"),
            service_in_state("Manual", "StartPending"),
            Warn,
        ),
        (
            service_in_state("Boot", "StopPending"),
            service("Automatic"),
            Warn,
        ),
        (
            Service::Unknown("Unavailable".into()),
            Service::Missing,
            Warn,
        ),
    ] {
        single(
            &Evidence {
                runtime: runtime(vgk, vgc),
                ..baseline()
            },
            "vanguard",
            expected,
            None,
            None,
        );
    }
}

#[test]
fn concurrent_pawnio_runtime_is_evidence_only_and_does_not_change_readiness() {
    let mut e = baseline();
    let before = evaluate_fixture(&e);
    e.runtime.pawnio_service = "Running".into();
    e.runtime.managed_pawnio_service = "Not Installed".into();
    e.runtime.riot_client_running = Some(true);
    e.runtime.valorant_game_running = Some(true);
    let after = evaluate_fixture(&e);
    assert_eq!(before.overall, after.overall);
    assert_eq!(before.checks, after.checks);
    assert!(after.tags.is_empty());
}

#[test]
fn disabled_start_type_blocks_on_either_service_even_if_peer_unreadable() {
    let denied = Service::Unknown("Unavailable 0x80070005".into());
    for (vgk, vgc) in [
        (service("System"), service("Disabled")),
        (service("Disabled"), denied),
        (
            Service::Missing,
            Service::Present {
                state: Err("Unavailable".into()),
                start: Ok("Disabled"),
            },
        ),
    ] {
        single(
            &Evidence {
                runtime: runtime(vgk, vgc),
                ..baseline()
            },
            "vanguard",
            Fail,
            Some(Tag::VanguardServiceBlocked),
            Some("VAN1067"),
        );
    }
}

#[test]
fn no_evidence_results_in_nine_warnings_and_no_guessed_failures() {
    let why = "Unavailable 0x80070005";
    let r = evaluate_fixture(&Evidence {
        os: Err(why.into()),
        uefi: Err(why.into()),
        layout: Err(why.into()),
        secure_boot: Err(why.into()),
        efi: None,
        tpm: Err(why.into()),
        ci: Err(why.into()),
        debugger: Err(why.into()),
        dma: Err(why.into()),
        runtime: runtime(Service::Unknown(why.into()), Service::Unknown(why.into())),
    });
    assert_eq!(
        (r.overall, r.blocker_count, r.warning_count),
        (ReadyWithWarnings, 0, 9)
    );
    assert!(r.tags.is_empty());
    assert!(
        r.checks
            .iter()
            .all(|c| c.observed_value.contains(why) && c.related_code.is_none())
    );
    assert_eq!(r.vanguard_services.vgc_status, why);
}

fn hvci_fixture(ci: Probe<u32>, raw: diag_model::HvciSources) -> ValorantReadinessReport {
    evaluate(
        &Evidence { ci, ..baseline() },
        &PlatformFlags {
            vbs_status: "Running".into(),
            hvci_memory_integrity: raw.wmi_running,
            hvci_sources: Some(raw),
            ..Default::default()
        },
    )
}
#[test]
fn running_vbs_and_explicit_off_are_not_a_firmware_error() {
    let r = hvci_fixture(
        Ok(0xE001),
        diag_model::HvciSources {
            scenario_enabled: Some(false),
            wmi_running: Some(false),
            wmi_configured: Some(false),
            ..Default::default()
        },
    );
    assert_eq!(
        r.hvci.as_ref().unwrap().state,
        diag_model::HvciState::OffBySetting
    );
    let row = item(&r, "hvci");
    assert_eq!(row.status, Warn);
    assert_eq!(row.related_code.as_deref(), Some("VAN: RESTRICTION: 5"));
    assert_eq!(r.blocker_count, 0);
    assert_eq!(r.warning_count, 1);
}
#[test]
fn hvci_pending_ambiguous_and_unavailable_are_distinct() {
    use diag_model::{HvciSources, HvciState::*};
    let configured = HvciSources {
        wmi_running: Some(false),
        scenario_enabled: Some(true),
        ..Default::default()
    };
    for (ci, sources, state) in [
        (Ok(CI_ENABLED), configured.clone(), ConfiguredNotRunning),
        (
            Ok(CI_ENABLED),
            HvciSources {
                mdm_policy: Some(2),
                ..Default::default()
            },
            ConfiguredNotRunning,
        ),
        (
            Ok(CI_ENABLED),
            HvciSources {
                mdm_policy: Some(2),
                scenario_enabled: Some(false),
                ..Default::default()
            },
            ConflictingEvidence,
        ),
        (
            Ok(CI_ENABLED | HVCI),
            configured.clone(),
            ConflictingEvidence,
        ),
        (
            Ok(CI_ENABLED),
            HvciSources {
                wmi_running: Some(false),
                volatile_enabled: Some(true),
                ..Default::default()
            },
            ConflictingEvidence,
        ),
        (Ok(CI_ENABLED | 0x800), HvciSources::default(), AuditMode),
        (Ok(CI_ENABLED), HvciSources::default(), Off),
        (
            Err("Unavailable".into()),
            HvciSources {
                scenario_enabled: Some(true),
                ..Default::default()
            },
            Unknown,
        ),
    ] {
        let r = hvci_fixture(ci, sources);
        assert_eq!(r.hvci.as_ref().unwrap().state, state);
        assert_eq!(item(&r, "hvci").status, Warn);
        assert_ne!(item(&r, "hvci").related_code.as_deref(), Some("VAN9005"));
    }
}
#[test]
fn firmware_gap_reference_requires_both_vbs_start_failure_and_firmware_evidence() {
    let flags = PlatformFlags {
        vbs_status: "EnabledNotRunning".into(),
        ..Default::default()
    };
    let mut e = Evidence {
        ci: Ok(CI_ENABLED),
        ..baseline()
    };
    assert_eq!(
        item(&evaluate(&e, &flags), "hvci").related_code.as_deref(),
        Some("VAN: RESTRICTION: 5")
    );
    e.tpm = Ok(Tpm::Missing);
    assert_eq!(
        item(&evaluate(&e, &flags), "hvci").related_code.as_deref(),
        Some("VAN9005")
    );
    e.tpm = Err("Unavailable".into());
    assert_eq!(
        item(&evaluate(&e, &flags), "hvci").related_code.as_deref(),
        Some("VAN: RESTRICTION: 5")
    );
}
#[test]
fn audit_flag_with_enforcement_is_not_reported_as_disabled() {
    let r = hvci_fixture(Ok(CI_ENABLED | HVCI | 0x800), Default::default());
    let c = item(&r, "hvci");
    assert_eq!(c.status, Warn);
    assert_eq!(c.tag, None);
    assert_eq!(r.hvci.unwrap().state, diag_model::HvciState::AuditMode);
}
