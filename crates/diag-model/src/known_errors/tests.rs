use super::*;
use crate::{UpdateConfig, code_catalog};

#[test]
fn old_update_settings_are_compatible_and_short_intervals_are_clamped() {
    let old: UpdateConfig =
        serde_json::from_str(r#"{"enabled":false,"skipped_version":"0.8.1"}"#).unwrap();
    assert!(!old.enabled);
    assert_eq!(old.skipped_version, "0.8.1");
    assert!(old.rules_enabled && old.rules_auto_update);
    assert_eq!(old.rules_check_interval_mins, 360);
    assert_eq!(old.rules_startup_delay_secs, 4);
    assert_eq!(
        old.rules_manifest_url,
        "https://eucchguyc-spec.github.io/pc-diag/rules/known-errors-manifest.json"
    );
    let custom: UpdateConfig =
        serde_json::from_str(r#"{"rules_auto_update":false,"rules_check_interval_mins":1}"#)
            .unwrap();
    assert_eq!(custom.rules_check_interval_mins, 30);
    assert!(!custom.rules_auto_update);
}

#[test]
fn curated_rules_keep_device_advice_and_bilingual_reference_text() {
    let index = builtin_known_errors_index();
    let usb = index.find_cm_problem(43, true).unwrap();
    assert_eq!(usb.id, "win-pnp-code-43-usb");
    assert_eq!(
        usb.spec,
        "USB device descriptor request failed or hardware reported failure"
    );
    assert_eq!(usb.causes[1], "裝置主控晶片異常");
    assert!(usb.check.contains("USB"));
    let general = index.find_cm_problem(43, false).unwrap();
    assert!(!general.spec.contains("USB"));
    assert_eq!(general.title, "CM_PROB_FAILED_POST_START");

    let whea = KnownErrorMatchCriteria {
        event_id: Some(19),
        event_channel: Some("system".into()),
        keyword_contains: Some("Microsoft-Windows-WHEA-Logger".into()),
        ..Default::default()
    };
    let corrected = index.find(&whea).unwrap();
    assert_eq!(corrected.id, "whea-19-corrected");
    assert!(
        index
            .find(&KnownErrorMatchCriteria {
                keyword_contains: Some("Microsoft-Windows-WindowsUpdateClient".into()),
                ..whea
            })
            .is_none()
    );
    for (query, rule) in [
        ("WHEA 19", corrected),
        ("bugcheck 0x124", index.bugcheck(0x124).unwrap()),
        ("LKE 141", index.live_dump(0x141).unwrap()),
    ] {
        let d = code_catalog::lookup(query)[0];
        assert_eq!(d.symbol, rule.title);
        assert_eq!(d.spec, rule.spec);
        assert_eq!(d.causes, rule.causes);
        assert_eq!(d.check_locations.join(" · "), rule.check);
        assert_ne!(
            code_catalog::lookup_localized(query, true)[0].spec,
            rule.spec
        );
        assert_eq!(rule.source, "curated");
        assert!(!rule.needs_review);
    }
}

#[test]
fn wireless_event_rules_are_provider_scoped_and_ids_are_unique() {
    let db = builtin_known_errors_index();
    let ids = db
        .entries()
        .iter()
        .map(|rule| &rule.id)
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(ids.len(), db.len());
    let lookup = |channel: &str, provider: &str, event_id| {
        db.find(&KnownErrorMatchCriteria {
            event_channel: Some(channel.into()),
            keyword_contains: Some(provider.into()),
            event_id: Some(event_id),
            ..Default::default()
        })
        .map(|rule| rule.id.as_str())
    };
    for (provider, prefix, numbers) in [
        ("Microsoft-Windows-WHEA-Logger", "whea", &[17, 18][..]),
        ("BTHUSB", "bthusb", &[3, 17, 18, 34][..]),
        ("Netwtw14", "netwtw", &[5002, 5005, 5007][..]),
        ("Microsoft-Windows-NDIS", "ndis", &[10400][..]),
        (
            "Microsoft-Windows-WLAN-AutoConfig",
            "wlan-autoconfig",
            &[4001, 4003, 8002, 8003, 10002][..],
        ),
    ] {
        let channel = if prefix == "wlan-autoconfig" {
            "Microsoft-Windows-WLAN-AutoConfig/Operational"
        } else {
            "System"
        };
        for &id in numbers {
            let key = format!("{prefix}-{id}");
            assert_eq!(lookup(channel, provider, id), Some(key.as_str()));
            assert_eq!(lookup(channel, "UnrelatedProvider", id), None);
        }
    }
    assert_eq!(
        db.find_cm_problem(43, true).unwrap().id,
        "win-pnp-code-43-usb"
    );
    for code in [10, 43, 45] {
        for (name, prefix) in [("Wi-Fi", "wifi"), ("Bluetooth", "bluetooth")] {
            let rule = db
                .find(&KnownErrorMatchCriteria {
                    cm_prob_code: Some(code),
                    keyword_contains: Some(name.into()),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(rule.id, format!("{prefix}-code-{code}"));
        }
    }
}

#[test]
fn index_respects_every_predicate_and_specificity_without_copying_candidates() {
    let specific = KnownErrorMatchCriteria {
        cm_prob_code: Some(43),
        event_channel: Some("System".into()),
        event_id: Some(219),
        vid_pid_prefix: Some(r"USB\VID_045e".into()),
        driver_name: Some("Example.SYS".into()),
        keyword_contains: Some("舊版".into()),
        ..Default::default()
    };
    let rule = |id: &str, c: KnownErrorMatchCriteria| KnownErrorRule {
        id: id.into(),
        match_criteria: c,
        ..Default::default()
    };
    let index = KnownErrorsIndex::new(KnownErrorsDb {
        entries: vec![
            rule(
                "general",
                KnownErrorMatchCriteria {
                    cm_prob_code: Some(43),
                    ..Default::default()
                },
            ),
            rule("specific", specific.clone()),
            rule(
                "text-only",
                KnownErrorMatchCriteria {
                    keyword_contains: Some("fixture".into()),
                    ..Default::default()
                },
            ),
            rule(
                "stop",
                KnownErrorMatchCriteria {
                    bugcheck_code: Some("0x00000124".into()),
                    ..Default::default()
                },
            ),
            rule(
                "live",
                KnownErrorMatchCriteria {
                    live_dump_code: Some("0x124".into()),
                    ..Default::default()
                },
            ),
        ],
        ..Default::default()
    });
    let q = KnownErrorMatchCriteria {
        event_channel: Some("system".into()),
        driver_name: Some("example.sys".into()),
        vid_pid_prefix: Some(r"usb\vid_045E&PID_ABCD".into()),
        keyword_contains: Some("裝置使用舊版驅動".into()),
        ..specific
    };
    let r = index.find(&q).unwrap();
    assert_eq!(r.id, "specific");
    assert!(std::ptr::eq(index.clone().by_id("specific").unwrap(), r));
    for other in [
        KnownErrorMatchCriteria {
            event_channel: None,
            ..q.clone()
        },
        KnownErrorMatchCriteria {
            event_id: Some(20),
            ..q.clone()
        },
        KnownErrorMatchCriteria {
            driver_name: None,
            ..q.clone()
        },
        KnownErrorMatchCriteria {
            vid_pid_prefix: Some(r"PCI\VID_045E".into()),
            ..q.clone()
        },
        KnownErrorMatchCriteria {
            keyword_contains: Some("新版".into()),
            ..q
        },
    ] {
        assert_eq!(index.find(&other).unwrap().id, "general");
    }
    assert_eq!(
        index
            .find(&KnownErrorMatchCriteria {
                keyword_contains: Some("Some FIXTURE".into()),
                ..Default::default()
            })
            .unwrap()
            .id,
        "text-only"
    );
    assert_eq!(
        index
            .find(&KnownErrorMatchCriteria {
                bugcheck_code: Some("0x124".into()),
                ..Default::default()
            })
            .unwrap()
            .id,
        "stop"
    );
    assert_eq!(index.live_dump(0x124).unwrap().id, "live");
    assert!(
        index
            .find(&KnownErrorMatchCriteria {
                bugcheck_code: Some("0x+124".into()),
                ..Default::default()
            })
            .is_none()
    );
}

#[test]
fn unknown_fields_are_rejected_even_inside_match_criteria() {
    assert!(
        serde_json::from_str::<KnownErrorsDb>(r#"{"entries":[{"match_criteria":{"cmd":"bad"}}]}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<KnownErrorRule>(r#"{"script":"bad"}"#).is_err());
    assert!(serde_json::from_str::<KnownErrorsManifest>(r#"{"exec":true}"#).is_err());
}
