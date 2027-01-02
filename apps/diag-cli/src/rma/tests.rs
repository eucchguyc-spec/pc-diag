//! Only parse, transform and display synthetic values. No worker or disk access.
use super::*;
use crate::{Cli, Command};
use clap::Parser;
use diag_model::RmaVolumeInfo;

fn disk(n: u32, bus: &str, letter: char) -> Disk {
    Disk {
        disk_number: n,
        bus_type: bus.into(),
        model: format!("Example {n}"),
        unique_id: format!("Unique {n}"),
        size_bytes: 64 << 30,
        volumes: vec![RmaVolumeInfo {
            drive_letter: Some(letter),
            accessible: true,
            is_windows: true,
            ..Default::default()
        }],
        ..Default::default()
    }
}
fn inventory() -> Vec<Disk> {
    vec![
        Disk {
            is_system_disk: true,
            ..disk(0, "NVMe", 'C')
        },
        disk(1, "SATA", 'D'),
        disk(2, "USB", 'E'),
    ]
}
fn args(tokens: &[&str]) -> CloneArgs {
    let cli = Cli::try_parse_from(
        ["diag-cli", "rma", "clone"]
            .into_iter()
            .chain(tokens.iter().copied()),
    )
    .unwrap();
    let Command::Rma {
        action: Action::Clone(options),
    } = cli.command
    else {
        panic!("RMA clone expected")
    };
    options
}
fn no_prompt(_: &Disk, _: &str) -> Result<String, Error> {
    panic!("unexpected prompt")
}

#[test]
fn explicit_target_and_two_consents_are_independent() {
    let mut a = args(&[
        "--source",
        "live",
        "--target-disk",
        "2",
        "--confirm-wipe-disk",
        "2",
    ]);
    let disks = inventory();
    let base = Path::new(r"D:\app");
    let req = a
        .prepare(base, &disks, |d, s| {
            assert_eq!(d.disk_number, 2);
            assert_eq!(s, "live");
            Ok("WIPE DISK 2\n".into())
        })
        .unwrap();
    assert_eq!(req.target.unwrap().unique_id, "Unique 2");
    assert!(!req.options.allow_internal_target && req.options.offline_internal_san_policy);
    assert!(a.prepare(base, &disks, prompt).is_err());
    for value in ["", "WIPE DISK 1", "WIPE DISK 02", "wipe disk 2"] {
        a.confirm = Some(value.into());
        assert!(a.prepare(base, &disks, no_prompt).is_err());
    }
    a.confirm = Some(" WIPE DISK 2 ".into());
    assert!(a.prepare(base, &disks, no_prompt).is_ok());
    a.confirm_wipe_disk = Some(1);
    assert!(a.prepare(base, &disks, no_prompt).is_err());
    assert!(
        Cli::try_parse_from([
            "diag-cli",
            "rma",
            "clone",
            "--source",
            "live",
            "--confirm-wipe-disk",
            "2"
        ])
        .is_err()
    );
}

#[test]
fn dry_run_never_prompts_or_synthesizes_consent() {
    let mut a = args(&[
        "--source",
        "D:",
        "--target-disk",
        "2",
        "--confirm-wipe-disk",
        "2",
        "--dry-run",
    ]);
    let disks = inventory();
    let base = Path::new(r"D:\app");
    let req = a.prepare(base, &disks, no_prompt).unwrap();
    assert!(req.dry_run && req.confirmation.is_empty());
    assert_eq!(
        req.source,
        Source::OfflinePartition {
            drive_letter: 'D',
            disk_number: 1
        }
    );
    assert_eq!(req.options.scratch_dir, base);
    a.confirm = Some("WIPE DISK 1".into());
    assert_eq!(
        a.prepare(base, &disks, no_prompt).unwrap().confirmation,
        "WIPE DISK 1"
    );
    a.confirm_wipe_disk = None;
    a.confirm = Some("WIPE DISK 2".into());
    assert!(
        a.prepare(base, &disks, no_prompt)
            .unwrap()
            .confirmation
            .is_empty()
    );
    a.target_disk = Some(7);
    assert!(a.prepare(base, &disks, no_prompt).is_err());
}

#[test]
fn wim_and_internal_options_are_explicit_and_do_not_enable_usb_policy() {
    let a = args(&[
        "--source",
        r"D:\Images\Windows 11.wim",
        "--index",
        "3",
        "--mode",
        "internal-migration",
        "--allow-internal-target",
        "--target-disk",
        "1",
        "--confirm-wipe-disk",
        "1",
        "--confirm",
        "WIPE DISK 1",
        "--scratch-dir",
        r"C:\Scratch",
        "--restore-internal-san-policy",
        "--sync-pc-diag-tools",
        "--dry-run",
    ]);
    let req = a
        .prepare(Path::new(r"C:\app"), &inventory(), no_prompt)
        .unwrap();
    assert!(matches!(req.source, Source::WimFile { image_index: 3, .. }));
    assert!(
        req.options.allow_internal_target
            && req.options.restore_internal_san_policy
            && req.options.sync_pc_diag_tools
    );
    assert!(!req.options.offline_internal_san_policy);
    assert_eq!(req.target_mode, Mode::InternalMigration);
}

#[test]
fn capture_has_no_target_and_existing_images_cannot_be_recaptured() {
    let mut a = args(&[
        "--source",
        "c:",
        "--capture-only",
        "--keep-wim",
        r"D:\image.wim",
    ]);
    let disks = inventory();
    let base = Path::new(r"C:\app");
    let req = a.prepare(base, &disks, no_prompt).unwrap();
    assert_eq!(req.source, Source::LiveSystemC);
    assert!(req.target.is_none() && req.confirmation.is_empty());
    a.source = r"D:\existing.wim".into();
    assert!(a.prepare(base, &disks, no_prompt).is_err());
    assert!(
        Cli::try_parse_from([
            "diag-cli",
            "rma",
            "clone",
            "--source",
            "live",
            "--capture-only",
            "--keep-wim",
            r"D:\image.wim",
            "--target-disk",
            "2"
        ])
        .is_err()
    );
    let mut dup = inventory();
    dup.push(disk(5, "USB", 'D'));
    assert!(source("D:", 1, &dup).is_err());
    assert!(source("Z:", 1, &disks).is_err());
    assert!(source("D:x", 1, &disks).is_err());
}

#[test]
fn confirmation_explains_erasure_and_lists_unlettered_volumes() {
    let mut d = disk(2, "USB", 'E');
    d.volumes.push(RmaVolumeInfo {
        label: "Recovery".into(),
        file_system: "NTFS".into(),
        size_bytes: 1 << 30,
        ..Default::default()
    });
    let mut output = Vec::new();
    write_prompt(&mut output, &d, "C:").unwrap();
    let body = String::from_utf8(output).unwrap();
    for part in [
        "All partitions will be erased",
        "E:",
        "No drive letter | Recovery | NTFS | 1.00 GiB",
        "WIPE DISK 2",
    ] {
        assert!(body.contains(part), "{part}");
    }
}

#[test]
fn unknown_target_is_a_machine_readable_blocker_without_guessing_a_disk() {
    let a = args(&[
        "--source",
        "live",
        "--target-disk",
        "99",
        "--dry-run",
        "--format",
        "json",
    ]);
    let reason = a
        .prepare(Path::new(r"D:\app"), &inventory(), no_prompt)
        .unwrap_err();
    let mut out = Vec::new();
    assert!(a.blocked(&mut out, reason).is_err());
    let report: Report = serde_json::from_slice(&out).unwrap();
    assert!(!report.success && report.dry_run && !report.target_modified);
    assert_eq!(report.target_disk_number, Some(99));
    assert!(report.blockers[0].contains("Target disk not found"));
}

#[test]
fn inventory_includes_protection_evidence_in_both_output_formats() {
    let mut disks = inventory();
    disks[2].protection_unknown = true;
    disks[2].protection_notes = vec!["Pagefile path unavailable".into()];
    for format in [Format::Table, Format::Json] {
        let mut out = Vec::new();
        list(&mut out, format, &disks).unwrap();
        let body = String::from_utf8(out).unwrap();
        assert!(body.contains("Pagefile path unavailable"));
    }
}

#[test]
fn rendering_shows_deny_flags_and_never_confuses_a_blocked_plan_with_success() {
    let mut out = Vec::new();
    list(&mut out, Format::Json, &inventory()).unwrap();
    let rows: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(rows[0]["internal_migration_eligible"], false);
    assert_eq!(rows[1]["internal_migration_eligible"], true);
    assert_eq!(rows[1]["external_usb_eligible"], false);
    assert_eq!(rows[2]["external_usb_eligible"], true);
    assert_eq!(rows[2]["internal_migration_eligible"], false);
    let report = Report {
        dry_run: true,
        blockers: vec!["Missing consent".into()],
        target_required_bytes: Some(15 << 30),
        registry_plan: diag_core::rma_clone::build_registry_patch_plan(
            Mode::ExternalUsb,
            &RmaCloneOptions::default(),
        ),
        ..Default::default()
    };
    out.clear();
    print_report(&mut out, Format::Table, &report).unwrap();
    let body = String::from_utf8(out).unwrap();
    for key in [
        "DRY RUN",
        "TargetModified=false",
        "TargetRequired=15.00 GiB",
        "Blocked | Missing consent",
        "SanPolicy = 4",
    ] {
        assert!(body.contains(key), "{key}");
    }
}
