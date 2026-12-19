use super::*;
use crate::{Cli, Command};
use clap::Parser;
use diag_model::{ReadinessCheckItem, TimelineEntry};
fn fixture() -> UnifiedTimelineReport {
    let mut report = UnifiedTimelineReport {
        lookback_days: 14,
        ..Default::default()
    };
    for (id, time, lane, kind) in [
        (
            "earlier",
            "2026-01-01T00:00:00Z",
            TimelineLane::StorageIo,
            TimelineKind::Warning,
        ),
        (
            "origin",
            "2026-01-01T00:00:03.4Z",
            TimelineLane::BootPower,
            TimelineKind::Activity,
        ),
        (
            "later",
            "2026-01-01T00:00:08.2Z",
            TimelineLane::GpuDisplay,
            TimelineKind::Error,
        ),
    ] {
        report.entries.push(TimelineEntry {
            id: id.into(),
            timestamp_utc: time.parse().unwrap(),
            lane,
            kind,
            source: "disk 153".into(),
            summary: "value|field\nnew".into(),
            ..Default::default()
        });
    }
    report
}

#[test]
fn filtered_anchors_keep_the_original_clock_and_recount_rows() {
    let cli = Cli::try_parse_from([
        "diag-cli",
        "timeline",
        "--days",
        "14",
        "--lanes",
        "storage,gpu,bsod",
        "--errors-only",
        "--anchor",
        "origin",
        "--format",
        "json",
    ])
    .unwrap();
    let Command::Timeline(mut opts) = cli.command else {
        panic!()
    };
    let mut output = Vec::new();
    write_timeline(fixture(), &TimelineConfig::default(), &opts, &mut output).unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(doc["deltas"]["earlier"], "T-3.4s");
    assert_eq!(doc["deltas"]["later"], "T+4.8s");
    assert_eq!(doc["clusters"][0]["entry_count"], 2);
    assert_eq!(doc["lane_counts"]["StorageIo"], 1);
    assert_eq!(doc["entries"].as_array().unwrap().len(), 2);
    opts.format = Format::Md;
    output.clear();
    write_timeline(fixture(), &TimelineConfig::default(), &opts, &mut output).unwrap();
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("value\\|field new"));
    opts.anchor = Some("missing".into());
    assert!(matches!(
        write_timeline(
            fixture(),
            &TimelineConfig::default(),
            &opts,
            &mut Vec::new()
        ),
        Err(Error::Anchor)
    ));
}

#[test]
fn unknown_lanes_and_out_of_range_values_are_rejected() {
    for args in [
        vec!["timeline", "--lanes", "gpu,nope"],
        vec!["timeline", "--days", "0"],
        vec!["lookup", "KP41", "--p1", "0x"],
        vec!["lookup", "0x124", "--p1", "0x10000000000000000"],
        vec!["lookup", "KP41", "--format", "md"],
        vec!["valorant", "--format", "csv"],
    ] {
        assert!(Cli::try_parse_from(std::iter::once("diag-cli").chain(args)).is_err());
    }
    assert_eq!(hex("0Xff").unwrap(), 255);
    assert_eq!(hex("10").unwrap(), 16);
}
#[test]
fn lookup_json_preserves_spec_causes_locations_and_decoded_parameters() {
    let cli = Cli::try_parse_from([
        "diag-cli", "lookup", "0x124", "--p1", "4", "--format", "json",
    ])
    .unwrap();
    let Command::Lookup(opts) = cli.command else {
        panic!()
    };
    let mut out = Vec::new();
    lookup_in(opts, diag_model::builtin_known_errors_index(), &mut out).unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&out).unwrap();
    for key in ["check_locations", "causes", "decoded_params"] {
        assert!(!doc[0][key].as_array().unwrap().is_empty());
    }
    assert_eq!(doc[0]["parameters"]["p1"], "0x4");
}
#[test]
fn lookup_returns_a_new_rule_without_static_catalog_entry() {
    let cli =
        Cli::try_parse_from(["diag-cli", "lookup", "livedump 0xBCFE", "--format", "json"]).unwrap();
    let Command::Lookup(opts) = cli.command else {
        panic!()
    };
    let index = diag_model::KnownErrorsIndex::new(diag_model::KnownErrorsDb {
        db_version: 2026121802,
        entries: vec![diag_model::KnownErrorRule {
            title: "TEST_SYMBOL".into(),
            match_criteria: diag_model::KnownErrorMatchCriteria {
                live_dump_code: Some("0x0000BCFE".into()),
                ..Default::default()
            },
            needs_review: true,
            ..Default::default()
        }],
        ..Default::default()
    });
    let mut out = Vec::new();
    lookup_in(opts, &index, &mut out).unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc[0]["symbol"], "TEST_SYMBOL");
    assert_eq!(doc[0]["known_rule"]["needs_review"], true);
}
#[test]
fn valorant_cli_keeps_missing_vanguard_visible_even_if_platform_is_ready() {
    let mut report = ValorantReadinessReport {
        overall: OverallReadiness::Ready,
        ..Default::default()
    };
    report.vanguard_services.vgk_status = "Not Installed".into();
    report.vanguard_services.vgc_status = "Not Installed".into();
    let mut out = Vec::new();
    write_readiness(&report, View::Table, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.lines()
            .next()
            .unwrap()
            .contains("Vanguard not installed")
    );
    let json = readiness_json(&report).unwrap();
    assert_eq!(json["overall_scope"], "platform_preflight");
    assert_eq!(json["launch_observation"], "VanguardNotInstalled");
    assert_eq!(json["related_codes_are_references"], true);
}

#[test]
fn readiness_cli_renders_references_and_roundtrips_measured_fields() {
    let r = ValorantReadinessReport {
        overall: OverallReadiness::NotReady,
        blocker_count: 1,
        checks: vec![ReadinessCheckItem {
            id: "secure_boot".into(),
            label: "Secure Boot".into(),
            observed_value: "Disabled".into(),
            status: ReadinessStatus::Fail,
            related_code: Some("VAN9003".into()),
            check_location: Some("UEFI > Security".into()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut out = Vec::new();
    write_readiness(&r, View::Json, &mut out).unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert!(!doc["checks"][0]["causes"].as_array().unwrap().is_empty());
    assert_eq!(
        serde_json::from_slice::<ValorantReadinessReport>(&out).unwrap(),
        r
    );
    out.clear();
    write_readiness(&r, View::Table, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    for expected in ["NOT READY", "FAIL", "VAN9003", "UEFI > Security"] {
        assert!(text.contains(expected));
    }
    assert!(!text.contains("HVCI evidence"));
    assert!(doc.get("hvci").is_none());
}

#[test]
fn readiness_preserves_hvci_evidence_and_fits_the_full_restriction_code() {
    let code = "VAN: RESTRICTION: 5";
    let r = ValorantReadinessReport {
        overall: OverallReadiness::ReadyWithWarnings,
        warning_count: 1,
        checks: vec![
            ReadinessCheckItem {
                id: "tpm".into(),
                label: "TPM 2.0".into(),
                observed_value: "Context OK".into(),
                status: ReadinessStatus::Pass,
                ..Default::default()
            },
            ReadinessCheckItem {
                id: "hvci".into(),
                label: "HVCI / VBS".into(),
                observed_value: "Off · VBS Running".into(),
                status: ReadinessStatus::Warn,
                related_code: Some(code.into()),
                ..Default::default()
            },
        ],
        hvci: Some(diag_model::HvciReport {
            state: diag_model::HvciState::OffBySetting,
            vbs_status: "Running".into(),
            ci_options: Some(0xe001),
            sources: diag_model::HvciSources {
                scenario_enabled: Some(false),
                ..Default::default()
            },
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut output = Vec::new();
    write_readiness(&r, View::Json, &mut output).unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(doc["hvci"]["sources"]["scenario_enabled"], false);
    assert_eq!(doc["hvci"]["ci_options"], 0xe001);
    assert_eq!(doc["checks"][1]["related_code"], code);
    output.clear();
    write_readiness(&r, View::Table, &mut output).unwrap();
    let text = String::from_utf8(output).unwrap();
    let offsets = ["Observed", "Context OK", "Off · VBS Running"].map(|key| {
        let line = text.lines().find(|s| s.ends_with(key)).unwrap();
        line.strip_suffix(key).unwrap().chars().count()
    });
    assert_eq!(offsets, [offsets[0]; 3]);
    assert!(text.contains(code));
    assert!(text.find("HVCI evidence").unwrap() > text.find("vgc =").unwrap());
    for (_, value) in r.hvci.unwrap().rows(false) {
        assert!(text.contains(&cell(&value, false)));
    }
}
