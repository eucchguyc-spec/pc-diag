use super::*;
use diag_updater::apply::InstallLock;
use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
};
use zip::{ZipWriter, write::SimpleFileOptions};

fn folder() -> tempfile::TempDir {
    // The install lock disallows AppData, including the usual Windows TEMP.
    tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap()
}

fn archive(root: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
    let zip = root.join("modules.zip");
    let mut out = ZipWriter::new(File::create(&zip).unwrap());
    for &(name, bytes) in entries {
        let options = SimpleFileOptions::default();
        if name.ends_with('/') {
            out.add_directory(name, options).unwrap();
        } else {
            out.start_file(name, options).unwrap();
            out.write_all(bytes).unwrap();
        }
    }
    out.finish().unwrap();
    zip
}

#[test]
fn six_flattened_modules_only_with_sha256_and_license() {
    let dir = folder();
    let root = dir.path();
    let zip = archive(
        root,
        &[
            ("release_0_2_12/", b""),
            ("release_0_2_12/AMDFamily17.bin", b"abc"),
            ("release_0_2_12/intelmsr.BIN", b"abc"),
            ("release_0_2_12/LpcIO.bin", b"abc"),
            ("release_0_2_12/other/RyzenSMU.bin", b"abc"),
            ("SmbusI801.bin", b"abc"),
            ("SmbusPIIX4.bin", b"abc"),
            ("release_0_2_12/AppleT2Smc.bin", b"unused"),
            ("COPYING", b"license"),
        ],
    );
    let report = import_pawnio_modules_zip(&zip, root).unwrap();
    let kit = root.join("drivers/pawnio");
    assert_eq!(report.modules.len(), 6);
    assert_eq!(fs::read_dir(&kit).unwrap().count(), 7);
    assert_eq!(fs::read(kit.join(LICENSE)).unwrap(), b"license");
    let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    for (item, (name, _)) in report.modules.iter().zip(MODULES) {
        assert_eq!(item.name, name);
        assert_eq!(item.sha256, expected);
        assert_eq!(item.trust, ModuleTrust::UnlistedVersion);
        assert_eq!(fs::read(kit.join(name)).unwrap(), b"abc");
        assert_eq!(
            module_info(name, b"abc", expected).trust,
            ModuleTrust::OfficialVerified
        );
    }

    fs::write(kit.join("PawnIO.sys"), b"driver").unwrap();
    fs::write(kit.join("PawnIOLib.dll"), b"dll").unwrap();
    let zip = archive(
        root,
        &[("nested/IntelMSR.bin", b"new"), ("LICENSE", b"new license")],
    );
    import_pawnio_modules_zip(&zip, root).unwrap();
    assert_eq!(fs::read(kit.join("IntelMSR.bin")).unwrap(), b"new");
    assert_eq!(fs::read(kit.join(LICENSE)).unwrap(), b"new license");
    assert_eq!(fs::read(kit.join("SmbusI801.bin")).unwrap(), b"abc");
    assert_eq!(fs::read(kit.join("PawnIO.sys")).unwrap(), b"driver");
    assert_eq!(fs::read(kit.join("PawnIOLib.dll")).unwrap(), b"dll");
    assert_eq!(fs::read_dir(kit).unwrap().count(), 9);
}

#[test]
fn unsafe_or_ambiguous_entries_never_create_an_output_directory() {
    let dir = folder();
    let root = dir.path();
    for bad in [
        "../evil.bin",
        "src/../LpcIO.bin",
        r"C:\evil.bin",
        r"\LpcIO.bin",
        "/evil.bin",
        r"\\share\LpcIO.bin",
        r"hidden\..\LpcIO.bin",
        "x.bin:payload",
        "foo.exe",
        "PawnIOLib.DLL",
        "inner/PawnIO.Sys",
        "run.Bat",
        "run.ps1",
        "other/INTELMSR.BIN",
    ] {
        let zip = archive(root, &[("IntelMSR.bin", b"abc"), (bad, b"bad")]);
        assert!(import_pawnio_modules_zip(&zip, root).is_err(), "{bad}");
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
    let cases: [[(&str, &[u8]); 2]; 3] = [
        [("COPYING", b"docs"), ("Echo.bin", b"unknown")],
        [("IntelMSR.bin", b"abc"), ("LICENSE", b"binary\0")],
        [("IntelMSR.bin", b"abc"), ("LpcIO.bin", b"")],
    ];
    for entries in cases {
        let zip = archive(root, &entries);
        assert!(import_pawnio_modules_zip(&zip, root).is_err());
    }
    let zip = root.join("modules.zip");
    let mut out = ZipWriter::new(File::create(&zip).unwrap());
    out.start_file("IntelMSR.bin", SimpleFileOptions::default())
        .unwrap();
    out.write_all(b"abc").unwrap();
    out.add_symlink("LpcIO.bin", "../../evil", SimpleFileOptions::default())
        .unwrap();
    drop(out.finish().unwrap());
    assert!(import_pawnio_modules_zip(&zip, root).is_err());
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
}

#[test]
fn oversized_archive_and_expansion_rejected_before_publication() {
    let dir = folder();
    let root = dir.path();
    let zip = root.join("modules.zip");
    File::create(&zip)
        .unwrap()
        .set_len(MAX_ARCHIVE + 1)
        .unwrap();
    assert!(matches!(
        import_pawnio_modules_zip(&zip, root),
        Err(ModuleImportError::SizeLimit)
    ));
    let zip = archive(root, &[("IntelMSR.bin", &vec![0; MAX_FILE as usize + 1])]);
    assert!(matches!(
        import_pawnio_modules_zip(&zip, root),
        Err(ModuleImportError::SizeLimit)
    ));
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
}

#[test]
fn read_only_location_and_update_in_progress_leave_no_files() {
    assert!(matches!(
        ModuleImportError::destination(io::Error::from_raw_os_error(ERROR_WRITE_PROTECT.0 as i32)),
        ModuleImportError::ReadOnlyLocation
    ));
    let dir = folder();
    let root = dir.path();
    let zip = archive(root, &[("LpcIO.bin", b"abc")]);
    let original = root.metadata().unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(root, readonly).unwrap();
    let result = import_pawnio_modules_zip(&zip, root);
    fs::set_permissions(root, original).unwrap();
    assert!(matches!(result, Err(ModuleImportError::ReadOnlyLocation)));
    let lock = InstallLock::acquire(root).unwrap();
    assert!(import_pawnio_modules_zip(&zip, root).is_err());
    drop(lock);
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
}

#[test]
fn replacing_local_modules_does_not_modify_existing_hard_link_targets() {
    use diag_updater::service::file_id;
    let dir = folder();
    let root = dir.path();
    let kit = root.join("drivers/pawnio");
    fs::create_dir_all(&kit).unwrap();
    let other = root.join("diag-cli.exe");
    fs::write(&other, b"preserve").unwrap();
    let target = kit.join("LpcIO.bin");
    // Restricted Windows tokens and FAT volumes may not support hard links.
    // Still require a different file identity, never an in-place write.
    match fs::hard_link(&other, &target) {
        Ok(()) => assert_eq!(file_id(&target).unwrap(), file_id(&other).unwrap()),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported
            ) =>
        {
            fs::copy(&other, &target).map(|_| ()).unwrap()
        }
        Err(e) => panic!("hard link failed: {e}"),
    }
    let old_id = file_id(&target).unwrap();
    let zip = archive(root, &[("LpcIO.bin", b"new")]);
    import_pawnio_modules_zip(&zip, root).unwrap();
    assert_eq!(fs::read(&other).unwrap(), b"preserve");
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_ne!(file_id(&target).unwrap(), old_id);
}

#[test]
fn late_sharing_violation_restores_previous_contents_and_removes_new_files() {
    let dir = folder();
    let root = dir.path();
    let kit = root.join("drivers/pawnio");
    fs::create_dir_all(&kit).unwrap();
    fs::write(kit.join("IntelMSR.bin"), b"old").unwrap();
    fs::write(kit.join("LpcIO.bin"), b"locked").unwrap();
    let zip = archive(
        root,
        &[
            ("AMDFamily17.bin", b"new"),
            ("IntelMSR.bin", b"new"),
            ("LpcIO.bin", b"new"),
        ],
    );
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(kit.join("LpcIO.bin"))
        .unwrap();
    let result = import_pawnio_modules_zip(&zip, root);
    drop(lock);
    assert!(result.is_err());
    assert_eq!(fs::read(kit.join("IntelMSR.bin")).unwrap(), b"old");
    assert_eq!(fs::read(kit.join("LpcIO.bin")).unwrap(), b"locked");
    assert_eq!(fs::read_dir(kit).unwrap().count(), 2);
}
