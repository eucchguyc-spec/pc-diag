use super::*;
use crate::{Cli, Command};
use clap::Parser;

fn args(input: &str) -> Result<Args, clap::Error> {
    let cli = Cli::try_parse_from(
        ["diag-cli", "ram-test"]
            .into_iter()
            .chain(input.split_whitespace()),
    )?;
    let Command::RamTest(args) = cli.command else {
        unreachable!()
    };
    Ok(args)
}

#[test]
fn default_and_explicit_plan_match_the_model() {
    assert_eq!(
        args("").unwrap().config().unwrap(),
        RamTestConfig::default()
    );
    let a=args("--mib 16 --threads 80 --passes 999 --suite extended --bit-fade-wait 0 --enable-row-hammer --cache-bypass flush-all --no-large-pages --checkpoint data/ram/demo.json --export-xml sample.xml --export-html sample.html --dry-run --format json").unwrap();
    let c = a.config().unwrap();
    assert_eq!(c.requested_mib, Some(16));
    assert_eq!(c.passes, 999);
    assert_eq!(c.scheduling, CpuSchedulingMode::CustomCount(80));
    assert_eq!(c.patterns().len(), 15);
    assert_eq!(c.cache_bypass_mode, CacheBypassMode::FlushAll);
    assert!(!c.try_large_pages);
    assert_eq!(c.bit_fade_wait_secs, 0);
    let mut json = Vec::new();
    test(a, Path::new("no-files-are-read"), &mut json).unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&json).unwrap();
    assert_eq!(doc["dry_run"], true);
    assert_eq!(doc["patterns"].as_array().unwrap().len(), 15);
    let cmd = args("--cache-bypass off --suite quick --p-cores-only").unwrap();
    let c = cmd.config().unwrap();
    assert_eq!(c.cache_bypass_mode, CacheBypassMode::Off);
    assert_eq!(c.scheduling, CpuSchedulingMode::PCoresOnly);
    assert_eq!(c.patterns().len(), 5);
    assert!(!c.enable_row_hammer);
}

#[test]
fn reject_ambiguous_limits_and_bad_exports() {
    for invalid in [
        "--mib 0",
        "--passes 0",
        "--passes 1000",
        "--threads 0",
        "--p-cores-only --threads 16",
        "--suite unsupported",
        "--cache-bypass unsupported",
    ] {
        assert!(args(invalid).is_err(), "{invalid}");
    }
    for bad in [
        "--checkpoint unrelated.exe",
        "--export-xml config.toml",
        "--export-html out.xml",
        "--export-html ../out.html",
    ] {
        assert!(args(bad).unwrap().config().is_err(), "{bad}");
    }
}

#[test]
fn nonpassing_results_and_metadata_are_separate_from_control_sequences() {
    for outcome in [
        RamTestResult::Cancelled,
        RamTestResult::Fail,
        RamTestResult::AbortedWatchdog,
        RamTestResult::Running,
        RamTestResult::Pass,
    ] {
        let r = RamTestReport {
            result: outcome,
            ..Default::default()
        };
        assert_eq!(ensure_pass(&r).is_ok(), outcome == RamTestResult::Pass);
    }
    let imported = ImportedMemtest86Report {
        tool_version: Some("12.0".into()),
        source_filename: "demo.xml".into(),
        result_status: Some("PASS\n\u{1b}[0m|injected".into()),
        ..Default::default()
    };
    let mut buf = Vec::new();
    imported_table(&mut buf, &imported).unwrap();
    let lines = String::from_utf8(buf).unwrap();
    assert!(!lines.contains('\u{1b}') && !lines.contains("|injected"));
    assert_eq!(lines.lines().count(), 3);
    assert!(lines.contains("ECC corrected=-"));
}
