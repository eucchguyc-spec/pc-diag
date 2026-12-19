use super::*;
use std::io::{Seek, SeekFrom};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn folder() -> tempfile::TempDir {
    // The updater refuses AppData. Keep synthetic fixtures next to the test
    // binary, away from a real installation and the user's settings.
    tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap()
}

fn put(root: &Path, name: &str, data: &[u8]) {
    let file = root.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, data).unwrap();
}

fn archive(root: &Path, files: &[(&str, &[u8])]) -> File {
    prepare_staging(root).unwrap();
    let file = File::create_new(root.join(STAGING).join("update.zip")).unwrap();
    let mut writer = ZipWriter::new(file);
    for &(name, bytes) in files {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        if name.ends_with('/') {
            writer.add_directory(name, options).unwrap();
        } else {
            writer.start_file(name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
    }
    writer.finish().unwrap()
}

// Exercise the real extraction and rename code using synthetic bytes only.
const BUNDLE: [(&str, &[u8]); 12] = [
    ("diag-ui.exe", b"new UI"),
    ("redist/PawnIO_setup.exe", b"official setup"),
    ("drivers/pawnio/IntelMSR.bin", b"official module"),
    ("drivers/pawnio/AMDFamily17.bin", b"official module"),
    ("drivers/pawnio/LpcIO.bin", b"official module"),
    ("drivers/pawnio/RyzenSMU.bin", b"official module"),
    ("drivers/pawnio/SmbusI801.bin", b"official module"),
    ("drivers/pawnio/SmbusPIIX4.bin", b"official module"),
    ("drivers/pawnio/COPYING-Modules.txt", b"license"),
    ("drivers/pawnio/THIRD_PARTY_NOTICES.md", b"notice"),
    ("drivers/pawnio/PawnIO.Modules-0.2.12-source.zip", b"source"),
    ("diag-cli.exe", b"new CLI"),
];

#[test]
fn installer_pin_and_bundle_contract_checked_before_replacement() {
    let dir = folder();
    let root = dir.path();
    put(root, INSTALLER, b"original setup");
    let archive_file = archive(root, &BUNDLE);
    assert!(matches!(
        extract_zip_safely(archive_file, root),
        Err(e) if e.to_string() == "Update:PawnioHashMismatch"
    ));
    assert!(!root.join(STAGING).exists());
    for index in [1, 2] {
        let mut tampered = BUNDLE;
        tampered[index].1 = b"wrong";
        let file = archive(root, &tampered);
        assert!(matches!(
            archive::synthetic_bundle(file, root),
            Err(e) if e.to_string() == "Update:PawnioHashMismatch"
        ));
    }
    for bad in [
        "redist/other.exe",
        "redist/pawnio_SETUP.exe",
        "redist/nested/PawnIO_setup.exe",
        "redist/../PawnIO_setup.exe",
        "redist/PawnIO_setup.exe:secret",
        "drivers/pawnio/PawnIO.sys",
        "drivers/pawnio/PawnIOLib.dll",
        "drivers/pawnio/file.exe",
        "drivers/pawnio/misc.bin",
        "drivers/pawnio/extra/misc.bin",
    ] {
        let file = archive(root, &[BUNDLE[0], BUNDLE[1], (bad, b"invalid")]);
        assert!(
            matches!(extract_zip_safely(file, root),
            Err(e) if e.to_string() != "Update:PawnioHashMismatch"),
            "{bad}"
        );
        assert!(!root.join(STAGING).exists());
    }
    for index in 2..=10 {
        let mut incomplete = BUNDLE.to_vec();
        incomplete.remove(index);
        let file = archive(root, &incomplete);
        assert!(matches!(extract_zip_safely(file, root),
            Err(e) if e.to_string() == "Update:IncompletePawnioBundle"));
    }
    let file = archive(root, &[BUNDLE[0], ("redist/", b"")]);
    assert!(matches!(extract_zip_safely(file, root),
        Err(e) if e.to_string() == "Update:MissingPawnioInstaller"));
    assert_eq!(fs::read(root.join(INSTALLER)).unwrap(), b"original setup");
    assert!(!root.join("diag-ui.exe").exists());
    assert!(!root.join("drivers").exists());
}

#[test]
fn installer_only_update_cleans_only_owned_backups_without_driver_directory() {
    let dir = folder();
    let root = dir.path();
    put(root, INSTALLER, b"old setup");
    put(root, "redist/PawnIO_setup.exe.old", b"older backup");
    let keep = [
        "redist/other.exe.old",
        "redist/PawnIO_setup.exe.text.old",
        "redist/other/PawnIO_setup.exe.old",
    ];
    for name in keep {
        put(root, name, b"user");
    }
    let file = archive(root, &[BUNDLE[0], ("redist/", b""), BUNDLE[1], BUNDLE[11]]);
    let files = archive::synthetic_bundle(file, root).unwrap();
    assert!(files.has_installer());
    replace_files_with_rollback(root, files).unwrap();
    assert_eq!(fs::read(root.join(INSTALLER)).unwrap(), b"official setup");
    cleanup_old_artifacts(root);
    assert!(!root.join("drivers").exists());
    assert_eq!(fs::read_dir(root.join("redist")).unwrap().count(), 4);
    for name in keep {
        assert_eq!(fs::read(root.join(name)).unwrap(), b"user");
    }
}

#[test]
fn full_bundle_preserves_custom_modules_and_old_portable_images_even_after_restart() {
    let dir = folder();
    let root = dir.path();
    put(root, INSTALLER, b"old setup");
    for name in [
        "PawnIO.sys",
        "PawnIOLib.dll",
        "COPYING-PawnIO.txt",
        "IntelMSR.bin",
    ] {
        put(&root.join("drivers/pawnio"), name, b"user");
    }
    let file = archive(root, &BUNDLE);
    let files = archive::synthetic_bundle(file, root).unwrap();
    replace_files_with_rollback(root, files).unwrap();
    cleanup_old_artifacts(root);
    for (name, contents) in BUNDLE {
        if name != "drivers/pawnio/IntelMSR.bin" {
            assert_eq!(fs::read(root.join(name)).unwrap(), contents);
        }
    }
    for name in [
        "PawnIO.sys",
        "PawnIOLib.dll",
        "COPYING-PawnIO.txt",
        "IntelMSR.bin",
    ] {
        assert_eq!(
            fs::read(root.join("drivers/pawnio").join(name)).unwrap(),
            b"user"
        );
    }
    assert!(!root.join("redist/PawnIO_setup.exe.old").exists());
    assert!(!root.join(STAGING).exists());
}

#[test]
fn late_failure_rolls_back_application_installer_and_modules_as_one_batch() {
    let dir = folder();
    let root = dir.path();
    put(root, "diag-ui.exe", b"old UI");
    put(root, INSTALLER, b"old setup");
    put(root, "drivers/pawnio/IntelMSR.bin", b"custom");
    let file = archive(root, &BUNDLE);
    let files = archive::synthetic_bundle(file, root).unwrap();
    let err = transaction::fail_after_installer(root, files).unwrap_err();
    assert_eq!(err.to_string(), "Test:AfterInstaller");
    assert_eq!(fs::read(root.join("diag-ui.exe")).unwrap(), b"old UI");
    assert_eq!(fs::read(root.join(INSTALLER)).unwrap(), b"old setup");
    assert_eq!(
        fs::read(root.join("drivers/pawnio/IntelMSR.bin")).unwrap(),
        b"custom"
    );
    assert_eq!(
        fs::read_dir(root.join("drivers/pawnio")).unwrap().count(),
        1
    );
    assert!(!root.join("diag-cli.exe").exists());
    assert!(!root.join(STAGING).exists());
}

#[test]
fn rejects_windows_aliases_unsafe_names_and_case_duplicates_before_extraction() {
    let dir = folder();
    let root = dir.path();
    put(root, "diag-ui.exe", b"old");
    for bad in [
        "../evil.exe",
        r"C:\evil.exe",
        "/evil",
        r"\evil.exe",
        r"\\share\evil.exe",
        r"drivers\pawnio\..\evil.exe",
        "drivers/pawnio/foo..bin",
        "drivers/pawnio/aux.sys",
        "drivers/pawnio/x.bin:evil",
        "drivers/pawnio/COM1.dll",
        "drivers/pawnio/trailing. ",
        "drivers/pawnio/abc//x",
        "drivers/pawnio/./x",
        "drivers/pawnio/TEST~1.SYS",
        "drivers/pawnio/HIDDEN.OLD",
        "drivers/other/file",
        "DiAG-Ui.Exe",
        "config.toml/../diag-ui.exe",
        ".update_staging/payload/evil",
    ] {
        let file = archive(root, &[("diag-ui.exe", b"new"), (bad, b"bad")]);
        assert!(extract_zip_safely(file, root).is_err(), "{bad}");
        assert_eq!(fs::read(root.join("diag-ui.exe")).unwrap(), b"old");
        assert!(!root.join(STAGING).exists());
    }
}

#[test]
fn rejects_hidden_local_name_and_dos_reparse_attribute() {
    let dir = folder();
    for local in [true, false] {
        let mut zip = archive(dir.path(), &[("diag-ui.exe", b"new UI")]);
        if local {
            // Local filename disagrees with the benign central directory.
            zip.seek(SeekFrom::Start(30)).unwrap();
            zip.write_all(b"../evil.exe").unwrap();
        } else {
            let base = zip::ZipArchive::new(zip.try_clone().unwrap())
                .unwrap()
                .central_directory_start();
            zip.seek(SeekFrom::Start(base + 38)).unwrap();
            zip.write_all(&0x400_u32.to_le_bytes()).unwrap();
        }
        assert!(extract_zip_safely(zip, dir.path()).is_err());
        assert!(!dir.path().join(STAGING).exists());
    }
}

#[test]
fn symlinks_even_in_preserved_subtrees_are_rejected() {
    let dir = folder();
    let root = dir.path();
    for name in ["reports/hide", "drivers/pawnio/link"] {
        prepare_staging(root).unwrap();
        let file = File::create_new(root.join(STAGING).join("update.zip")).unwrap();
        let mut writer = ZipWriter::new(file);
        writer
            .start_file("diag-ui.exe", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"new").unwrap();
        writer
            .add_symlink(name, "../../other", SimpleFileOptions::default())
            .unwrap();
        assert!(extract_zip_safely(writer.finish().unwrap(), root).is_err());
        assert!(!root.join(STAGING).exists());
    }
}

#[test]
fn payload_integrity_and_uncompressed_lengths_are_checked_before_install() {
    let dir = folder();
    let root = dir.path();
    for crc in [true, false] {
        let mut file = archive(root, &[("diag-ui.exe", b"payload")]);
        let pos = zip::ZipArchive::new(file.try_clone().unwrap())
            .unwrap()
            .central_directory_start();
        // Damage central CRC32 or declare an oversized uncompressed member.
        file.seek(SeekFrom::Start(pos + if crc { 16 } else { 24 }))
            .unwrap();
        file.write_all(&0xfeff_fff0_u32.to_le_bytes()).unwrap();
        assert!(extract_zip_safely(file, root).is_err());
        assert!(!root.join("diag-ui.exe").exists());
        assert!(!root.join(STAGING).exists());
    }
}

#[test]
fn installs_nested_payload_without_amending_preserved_data_and_optional_drivers() {
    let dir = folder();
    let root = dir.path();
    let preserved = [
        "config.toml",
        "reports/a.md",
        "snapshots/b.json",
        "logs/log",
        "data/scans/a.bin",
    ];
    for name in preserved {
        put(root, name, b"user");
    }
    put(root, "diag-ui.exe", b"old UI");
    put(root, "drivers/pawnio/PawnIO.sys", b"old SYS");
    put(root, "drivers/pawnio/IntelMSR.bin", b"old MSR");
    put(root, "drivers/pawnio/other.bin", b"existing");
    let file = archive(
        root,
        &[
            ("diag-ui.exe", b"new UI"),
            ("diag-cli.exe", b"new CLI"),
            ("README.md", b"notes"),
            ("LICENSE", b"terms"),
            ("drivers/", b""),
            ("drivers/pawnio/", b""),
            ("drivers/pawnio/PawnIO.sys", b"new SYS"),
            (r"drivers\pawnio\IntelMSR.bin", b"new MSR"),
            ("drivers/pawnio/folder/extra.bin", b"extra"),
            ("CONFIG.TOML", b"bad"),
            ("reports/a.md", b"bad"),
            ("Snapshots/b.json", b"bad"),
            ("logs/log", b"bad"),
            ("data/scans/a.bin", b"bad"),
        ],
    );
    let files = extract_zip_safely(file, root).unwrap();
    assert_eq!(files.iter().len(), 7);
    replace_files_with_rollback(root, files).unwrap();
    assert!(!root.join(STAGING).exists());
    assert_eq!(fs::read(root.join("diag-ui.exe")).unwrap(), b"new UI");
    assert_eq!(
        fs::read(root.join("drivers/pawnio/PawnIO.sys.old")).unwrap(),
        b"old SYS"
    );
    assert_eq!(
        fs::read(root.join("drivers/pawnio/folder/extra.bin")).unwrap(),
        b"extra"
    );
    cleanup_old_artifacts(root);
    let file = archive(
        root,
        &[("diag-ui.exe", b"next UI"), ("diag-cli.exe", b"next CLI")],
    );
    let files = extract_zip_safely(file, root).unwrap();
    replace_files_with_rollback(root, files).unwrap();
    assert_eq!(fs::read(root.join("diag-ui.exe")).unwrap(), b"next UI");
    assert_eq!(
        fs::read(root.join("drivers/pawnio/PawnIO.sys")).unwrap(),
        b"new SYS"
    );
    assert_eq!(
        fs::read(root.join("drivers/pawnio/IntelMSR.bin")).unwrap(),
        b"new MSR"
    );
    assert_eq!(
        fs::read(root.join("drivers/pawnio/other.bin")).unwrap(),
        b"existing"
    );
    for name in preserved {
        assert_eq!(fs::read(root.join(name)).unwrap(), b"user");
    }
}

#[test]
fn user_mode_release_and_restart_preserve_imported_modules_and_portable_kits() {
    let kit = [
        "AMDFamily17.bin",
        "IntelMSR.bin",
        "LpcIO.bin",
        "RyzenSMU.bin",
        "SmbusI801.bin",
        "SmbusPIIX4.bin",
        "COPYING-Modules.txt",
        "PawnIOLib.dll",
        "PawnIO.sys",
        "COPYING-PawnIO.txt",
    ];
    for local in [&kit[..6], &kit[..7], &kit[..]] {
        let dir = folder();
        let root = dir.path();
        let drivers = root.join("drivers/pawnio");
        for name in local {
            put(&drivers, name, name.as_bytes());
        }
        put(root, "diag-ui.exe", b"old UI");
        let file = archive(
            root,
            &[
                ("diag-ui.exe", b"new UI"),
                ("diag-cli.exe", b"new CLI"),
                ("README.md", b"notes"),
                ("LICENSE", b"terms"),
            ],
        );
        let files = extract_zip_safely(file, root).unwrap();
        replace_files_with_rollback(root, files).unwrap();
        cleanup_old_artifacts(root);
        assert_eq!(fs::read(root.join("diag-ui.exe")).unwrap(), b"new UI");
        assert_eq!(fs::read_dir(&drivers).unwrap().count(), local.len());
        for name in local {
            assert_eq!(fs::read(drivers.join(name)).unwrap(), name.as_bytes());
        }
    }
}

#[test]
fn mid_transaction_driver_failure_restores_prior_exe_dll_sys_and_new_directories() {
    let dir = folder();
    let root = dir.path();
    put(root, "diag-ui.exe", b"old UI");
    put(root, "diag-ui.exe.old", b"earlier");
    put(root, "drivers/pawnio/PawnIOLib.dll", b"old DLL");
    put(root, "drivers/pawnio/PawnIO.sys", b"old SYS");
    let file = archive(
        root,
        &[
            ("diag-ui.exe", b"new UI"),
            ("drivers/pawnio/new/extra.bin", b"added"),
            ("drivers/pawnio/PawnIOLib.dll", b"new DLL"),
            ("drivers/pawnio/PawnIO.sys", b"new SYS"),
        ],
    );
    let files = extract_zip_safely(file, root).unwrap();
    let err = transaction::fail_driver(root, files).unwrap_err();
    assert_eq!(err.to_string(), "Test:LockedSys");
    assert_eq!(fs::read(root.join("diag-ui.exe")).unwrap(), b"old UI");
    assert_eq!(fs::read(root.join("diag-ui.exe.old")).unwrap(), b"earlier");
    assert_eq!(
        fs::read(root.join("drivers/pawnio/PawnIOLib.dll")).unwrap(),
        b"old DLL"
    );
    assert_eq!(
        fs::read(root.join("drivers/pawnio/PawnIO.sys")).unwrap(),
        b"old SYS"
    );
    assert!(!root.join("drivers/pawnio/new").exists());
    assert!(!root.join(STAGING).exists());
}

#[test]
fn recursive_cleanup_is_scoped_and_never_interrupts_another_installer() {
    let dir = folder();
    let root = dir.path();
    let release = [
        "diag-ui.exe.old",
        "diag-cli.exe.1234.old",
        "drivers/pawnio/PawnIO.sys.old",
        "drivers/pawnio/a/b/module.bin.123.old",
        ".update_staging/payload/stale",
    ];
    let keep = [
        "notes.old",
        "config.toml.old",
        "logs/capture.old",
        "reports/copy.old",
        "snapshots/old.old",
        "data/test.old",
        "drivers/other/mine.old",
    ];
    for name in release.into_iter().chain(keep) {
        put(root, name, b"test");
    }
    let lock = InstallLock::acquire(root).unwrap();
    assert!(InstallLock::acquire(root).is_err());
    let pin = pin_staging(root).unwrap();
    let zip = root.join(STAGING).join("update.zip");
    let partial = File::create_new(&zip).unwrap();
    let other_instance = || {
        std::thread::scope(|scope| {
            scope.spawn(|| cleanup_old_artifacts(root)).join().unwrap();
        })
    };
    other_instance();
    assert!(zip.is_file());
    for name in release {
        assert!(root.join(name).is_file(), "{name}");
    }
    // Cancelled downloads release staging while still holding the install
    // lock. Even in this window a second startup cannot remove old files.
    drop(partial);
    drop(pin);
    discard_staging(root);
    assert!(!root.join(STAGING).exists());
    other_instance();
    for name in &release[..4] {
        assert!(root.join(name).is_file(), "{name}");
    }
    drop(lock);
    put(root, release[4], b"stale");
    cleanup_old_artifacts(root);
    for name in keep {
        assert!(root.join(name).is_file(), "{name}");
    }
    for name in release {
        assert!(!root.join(name).exists(), "{name}");
    }
    assert!(!root.join(STAGING).exists());
    assert!(!root.join(".pc-diag-update.lock").exists());
    put(root, release[3], b"stale driver only");
    cleanup_old_artifacts(root);
    assert!(!root.join(release[3]).exists());
    assert!(!walk_backups(root, |_| true));
}

#[test]
fn readonly_locations_and_incomplete_rollback_never_lose_backups() {
    let dir = folder();
    let root = dir.path();
    assert!(is_directory_writable(root));
    assert!(fs::read_dir(root).unwrap().next().is_none());
    for name in ["Program Files", "Program Files (x86)", "AppData"] {
        let restricted = root.join(name).join("pc-diag");
        fs::create_dir_all(&restricted).unwrap();
        assert!(!is_directory_writable(&restricted));
        assert!(InstallLock::acquire(&restricted).is_err());
        assert!(fs::read_dir(&restricted).unwrap().next().is_none());
    }
    put(root, "diag-ui.exe.old", b"keep");
    put(root, ".update_staging/rollback-required", b"");
    assert!(prepare_staging(root).is_err());
    cleanup_old_artifacts(root);
    assert_eq!(fs::read(root.join("diag-ui.exe.old")).unwrap(), b"keep");
}

#[cfg(windows)]
#[test]
fn rename_while_previous_image_is_running_and_block_staged_writes() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let image = std::env::current_exe().unwrap();
    let test_flag = "PC_DIAG_TEST_HOLD_UPDATE_IMAGE";
    if std::env::var_os(test_flag).is_some() {
        assert_eq!(image.file_name().unwrap(), "diag-ui.exe");
        // Only this test's child reads its private pipe. Parent closure,
        // including unwinding, closes stdin and releases the old image.
        println!("fixture-ready");
        io::stdout().flush().unwrap();
        let _ = io::Read::read_exact(&mut io::stdin(), &mut [0u8]);
        return;
    }
    let dir = folder();
    let root = dir.path().join("portable 新版 1");
    fs::create_dir(&root).unwrap();
    let current = root.join("diag-ui.exe");
    fs::copy(image, &current).unwrap();
    let old = root.join("diag-ui.exe.old");
    let archive = archive(&root, &[("diag-ui.exe", b"verified bytes")]);
    let payload = extract_zip_safely(archive, &root).unwrap();
    let staged = root.join(".update_staging/payload/diag-ui.exe");
    assert!(OpenOptions::new().write(true).open(&staged).is_err());
    assert!(fs::rename(&staged, root.join("swapped")).is_err());
    assert!(fs::rename(root.join(STAGING), root.join("renamed")).is_err());

    let mut child = Command::new(&current)
        .args([
            "--exact",
            "--nocapture",
            "apply::tests::rename_while_previous_image_is_running_and_block_staged_writes",
        ])
        .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
        .env(test_flag, "child")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Wait for the copied executable to reach the test function so the
    // replacement exercises an actual running image, not a launch race.
    assert!(
        BufReader::new(child.stdout.as_mut().unwrap())
            .lines()
            .any(|line| line.is_ok_and(|s| s.ends_with("fixture-ready")))
    );
    let result = replace_files_with_rollback(&root, payload);
    let held = child.try_wait().unwrap().is_none();
    drop(child.stdin.take());
    let exited = child.wait().unwrap();
    assert!(held && exited.success());
    result.unwrap();
    assert!(old.is_file());
    assert_eq!(fs::read(current).unwrap(), b"verified bytes");
    cleanup_old_artifacts(&root);
    assert!(!old.exists());
}

#[cfg(windows)]
#[test]
fn native_sharing_violation_rolls_back_and_locked_old_file_is_retried_later() {
    let dir = folder();
    let root = dir.path();
    put(root, "diag-ui.exe", b"old UI");
    put(root, "drivers/pawnio/PawnIO.sys", b"old SYS");
    let file = archive(
        root,
        &[
            ("diag-ui.exe", b"new UI"),
            ("drivers/pawnio/PawnIO.sys", b"new SYS"),
        ],
    );
    let files = extract_zip_safely(file, root).unwrap();
    let lock = |p: &str| {
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(root.join(p))
            .unwrap()
    };
    let guard = lock("drivers/pawnio/PawnIO.sys");
    assert!(replace_files_with_rollback(root, files).is_err());
    drop(guard);
    assert_eq!(fs::read(root.join("diag-ui.exe")).unwrap(), b"old UI");
    assert_eq!(
        fs::read(root.join("drivers/pawnio/PawnIO.sys")).unwrap(),
        b"old SYS"
    );
    assert!(!root.join(STAGING).exists());
    put(root, "drivers/pawnio/PawnIO.sys.old", b"older SYS");
    let guard = lock("drivers/pawnio/PawnIO.sys.old");
    cleanup_old_artifacts(root);
    assert!(root.join("drivers/pawnio/PawnIO.sys.old").exists());
    drop(guard);
    cleanup_old_artifacts(root);
    assert!(!root.join("drivers/pawnio/PawnIO.sys.old").exists());
}
