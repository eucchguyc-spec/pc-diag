use super::*;

#[test]
fn startup_ignores_disabled_checks_without_consulting_network_or_cancellation() {
    for (enabled, check_on_startup) in [(false, false), (false, true), (true, false)] {
        let cfg = UpdateConfig {
            enabled,
            check_on_startup,
            ..Default::default()
        };
        let result = check_cancellable(&cfg, Path::new("."), false, false, &|| {
            panic!("a disabled check must not start")
        });
        assert!(matches!(result, Ok(UpdateState::Idle)));
    }
}

#[test]
fn skipped_version_is_manual_only() {
    let cfg = UpdateConfig {
        skipped_version: "888.0.0".into(),
        ..Default::default()
    };
    let release = UpdateManifest {
        version: cfg.skipped_version.clone(),
        ..Default::default()
    };
    let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
    assert!(matches!(
        decision(&cfg, dir.path(), release.clone(), false, false).unwrap(),
        UpdateState::Skipped { .. }
    ));
    assert!(matches!(
        decision(&cfg, dir.path(), release, true, false).unwrap(),
        UpdateState::UpdateAvailable { .. }
    ));
}

use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Write},
};
fn fixture(key: &SigningKey, kit: bool) -> (UpdateConfig, Vec<u8>, [u8; 64], Vec<u8>) {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for name in [
        "diag-ui.exe",
        "diag-cli.exe",
        "README.md",
        "LICENSE",
        "config.toml",
        "snapshots/session.json",
        "drivers/pawnio/PawnIO.sys",
    ] {
        if name.starts_with("drivers") && !kit {
            continue;
        }
        archive
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"new").unwrap();
    }
    let payload = archive.finish().unwrap().into_inner();
    let cfg = UpdateConfig {
        repo_owner: "unit".into(),
        repo_name: "diag".into(),
        ..Default::default()
    };
    let manifest=UpdateManifest{
        schema_version:1,
        channel:"stable".into(),
        published_at_utc:"2026-12-01T00:00:00Z".parse().unwrap(),
        version:"888.0.0".into(),
        notes_markdown:"測試".into(),
        asset_name:"pc-diag-v888.0.0-windows-x64.zip".into(),
        download_url:"https://github.com/unit/diag/releases/download/v888.0.0/pc-diag-v888.0.0-windows-x64.zip".into(),
        sha256:format!("{:x}",Sha256::digest(&payload)),
        size_bytes:payload.len() as u64,
        min_supported_from:Some("0.1.0".into()),
    };
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let signature = key.sign(&bytes).to_bytes();
    (cfg, bytes, signature, payload)
}

fn ephemeral() -> SigningKey {
    let mut seed = zeroize::Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut seed[..]).unwrap();
    SigningKey::from_bytes(&seed)
}

#[test]
fn signed_minimum_only_allows_browser_offer_and_never_starts_install() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let key = ephemeral();
    let (mut cfg, raw, _, _) = fixture(&key, false);
    let mut doc: UpdateManifest = serde_json::from_slice(&raw).unwrap();
    let auth = |doc: &UpdateManifest| {
        let bytes = serde_json::to_vec(doc).unwrap();
        let signature = key.sign(&bytes).to_bytes();
        manifest::authenticate(&bytes, &signature, &key.verifying_key(), &cfg)
    };
    doc.min_supported_from = Some("not-semver".into());
    assert!(matches!(auth(&doc), Err(Error::Version)));
    doc.min_supported_from = Some(VERSION.into());
    assert!(!manifest::requires_manual_install(&auth(&doc).unwrap().0).unwrap());
    doc.min_supported_from = Some("777.0.0".into());
    let signed = auth(&doc).unwrap();
    for manual in [false, true] {
        assert!(matches!(
            decision(&cfg,root,signed.0.clone(),manual,false).unwrap(),
            UpdateState::ReadOnlyLocation{manifest,reason}
                if manifest==doc && reason=="UpdateRequiresManualInstall"
        ));
    }
    cfg.skipped_version = "v888.0.0".into();
    assert!(matches!(
        decision(&cfg, root, signed.0.clone(), false, false).unwrap(),
        UpdateState::Skipped { .. }
    ));
    assert!(matches!(
        decision(&cfg, root, signed.0.clone(), true, false).unwrap(),
        UpdateState::ReadOnlyLocation { .. }
    ));
    assert!(matches!(
        commit_release(
            root,
            &signed,
            |_| panic!("no download"),
            || false,
            |_| panic!("no service changes")
        ),
        Err(Error::Minimum)
    ));
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
}

#[test]
fn signed_manifest_preserves_classic_route_and_binds_every_full_asset_field() {
    let key = ephemeral();
    let (cfg, raw, _, payload) = fixture(&key, false);
    let classic: UpdateManifest = serde_json::from_slice(&raw).unwrap();
    let mut doc: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    doc["pawnio_bundle"] = serde_json::json!({
        "asset_name": classic.asset_name.replace(".zip","-full.zip"),
        "download_url": classic.download_url.replace(".zip","-full.zip"),
        "sha256": "a".repeat(64),
        "size_bytes": 12345,
        "installer_sha256":diag_model::PAWNIO_INSTALLER_SHA256,
        "modules_version":diag_model::PAWNIO_MODULES_VERSION
    });
    let auth = |doc: &serde_json::Value| {
        let bytes = serde_json::to_vec(doc).unwrap();
        let sig = key.sign(&bytes).to_bytes();
        manifest::authenticate(&bytes, &sig, &key.verifying_key(), &cfg)
    };
    assert_eq!(
        serde_json::from_value::<UpdateManifest>(doc.clone()).unwrap(),
        classic
    );
    let full = auth(&doc).unwrap();
    assert_eq!(full.0.asset_name, "pc-diag-v888.0.0-windows-x64-full.zip");
    assert_eq!(full.0.sha256, "a".repeat(64));
    assert_eq!(full.0.size_bytes, 12345);
    for (field, bad) in [
        ("asset_name", "unsafe.zip"),
        ("download_url", "https://evil.example/installer.zip"),
        ("sha256", "broken"),
        ("installer_sha256", "bad"),
        ("modules_version", "unversioned"),
    ] {
        let mut bad_doc = doc.clone();
        bad_doc["pawnio_bundle"][field] = bad.into();
        assert!(auth(&bad_doc).is_err(), "{field}");
    }
    for (field, next) in [
        ("installer_sha256", "f".repeat(64)),
        ("modules_version", "0.2.13".to_owned()),
    ] {
        let mut next_doc = doc.clone();
        next_doc["pawnio_bundle"][field] = next.into();
        assert_eq!(auth(&next_doc).unwrap().0, classic);
    }
    // Even a correctly signed archive cannot claim to be the full package
    // while omitting its installer.
    doc["pawnio_bundle"]["size_bytes"] = payload.len().into();
    doc["pawnio_bundle"]["sha256"] = classic.sha256.into();
    let root = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
    let result = commit_release(
        root.path(),
        &auth(&doc).unwrap(),
        |s| download::stream_asset(payload.as_slice(), root.path(), &s.0, &mut |_| Ok(())),
        || false,
        |_| panic!("must not prepare hardware"),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("UnexpectedBundleContents")
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn signed_data_only_markers_cannot_authorize_an_application_update() {
    let key = ephemeral();
    let (cfg, raw, _, _) = fixture(&key, false);
    for marker in [
        serde_json::json!({"kind":"known-errors-db"}),
        serde_json::json!({"db_version":2026121801_u64}),
    ] {
        let mut mixed: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        mixed
            .as_object_mut()
            .unwrap()
            .extend(marker.as_object().unwrap().clone());
        let bytes = serde_json::to_vec(&mixed).unwrap();
        let sig = key.sign(&bytes).to_bytes();
        assert!(matches!(
            manifest::authenticate(&bytes, &sig, &key.verifying_key(), &cfg),
            Err(Error::Manifest)
        ));
        assert!(rules_updater::validate_rules_manifest(&bytes).is_err());
    }
}

#[test]
fn no_writes_before_authentication_and_no_install_on_service_error() {
    let folder = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
    let root = folder.path();
    let key = ephemeral();
    let (cfg, raw, signature, payload) = fixture(&key, true);
    let mut altered = raw.clone();
    altered[4] ^= 1;
    for (doc, public) in [
        (&altered, key.verifying_key()),
        (&raw, ephemeral().verifying_key()),
    ] {
        let result = manifest::authenticate(doc, &signature, &public, &cfg).and_then(|signed| {
            commit_release(
                root,
                &signed,
                |_| panic!("must not download"),
                || false,
                |_| panic!("must not touch services"),
            )
        });
        assert!(matches!(result, Err(Error::Signature)));
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    }

    let signed = manifest::authenticate(&raw, &signature, &key.verifying_key(), &cfg).unwrap();
    let current = root.join("diag-ui.exe");
    let driver = root.join("drivers/pawnio/PawnIO.sys");
    fs::create_dir_all(driver.parent().unwrap()).unwrap();
    for f in [&current, &driver] {
        fs::write(f, b"old").unwrap();
    }
    for reason in ["PawnIO:AbortSharedInUse", "PawnIO:ShutdownTimeout"] {
        let result = commit_release(
            root,
            &signed,
            |s| download::stream_asset(payload.as_slice(), root, &s.0, &mut |_| Ok(())),
            || false,
            |kit| {
                assert!(kit);
                assert_eq!(fs::read(&current)?, b"old");
                Err(io::Error::other(reason))
            },
        );
        assert_eq!(result.unwrap_err().to_string(), reason);
        assert_eq!(fs::read(&current).unwrap(), b"old");
        assert_eq!(fs::read(&driver).unwrap(), b"old");
        assert!(!root.join(".update_staging").exists());
        assert!(!root.join("diag-ui.exe.old").exists());
    }
}

#[test]
fn signed_release_end_to_end_with_and_without_pawnio() {
    let key = ephemeral();
    // CI repeats this test on the actual artifacts before any signing secret
    // is available. Neither the setup program nor the staged app is executed.
    if let Some(path) = std::env::var_os("PC_DIAG_QA_RELEASE") {
        check_built_release(Path::new(&path), &key);
    }
    for kit in [false, true] {
        let folder =
            tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let root = folder.path();
        let (cfg, raw, signature, payload) = fixture(&key, kit);
        let signed = manifest::authenticate(&raw, &signature, &key.verifying_key(), &cfg).unwrap();
        assert!(matches!(
            decision(&cfg, root, signed.0.clone(), true, false).unwrap(),
            UpdateState::UpdateAvailable { .. }
        ));
        for name in [
            "config.toml",
            "snapshots/session.json",
            "diag-ui.exe",
            "drivers/pawnio/PawnIO.sys",
        ] {
            let p = root.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"old").unwrap();
        }
        let mut states = Vec::new();
        let result = commit_release(
            root,
            &signed,
            |s| {
                download::stream_asset(payload.as_slice(), root, &s.0, &mut |update| {
                    states.push(update);
                    Ok(())
                })
            },
            || false,
            |included| {
                assert_eq!(included, kit);
                Ok(())
            },
        )
        .unwrap();
        assert!(matches!(result, UpdateState::ReadyToRestart { .. }));
        assert!(matches!(states.last(), Some(UpdateState::Verifying { .. })));
        assert_eq!(fs::read(root.join("diag-ui.exe")).unwrap(), b"new");
        assert_eq!(fs::read(root.join("diag-cli.exe")).unwrap(), b"new");
        assert_eq!(fs::read(root.join("config.toml")).unwrap(), b"old");
        assert_eq!(
            fs::read(root.join("snapshots/session.json")).unwrap(),
            b"old"
        );
        assert_eq!(
            fs::read(root.join("drivers/pawnio/PawnIO.sys")).unwrap(),
            if kit { b"new" } else { b"old" }
        );
        cleanup_old_artifacts(root);
        for name in [
            ".update_staging",
            "diag-ui.exe.old",
            "drivers/pawnio/PawnIO.sys.old",
        ] {
            assert!(!root.join(name).exists());
        }
    }
}

fn check_built_release(dir: &Path, key: &SigningKey) {
    let raw = fs::read(dir.join("manifest.json")).unwrap();
    let sig = key.sign(&raw).to_bytes();
    let signed =
        manifest::authenticate(&raw, &sig, &key.verifying_key(), &UpdateConfig::default()).unwrap();
    assert!(signed.0.asset_name.ends_with("-windows-x64-full.zip"));
    let classic: UpdateManifest = serde_json::from_slice(&raw).unwrap();
    assert!(classic.asset_name.ends_with("-windows-x64.zip"));
    let folder = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
    let root = folder.path();
    let kit = root.join("drivers/pawnio");
    fs::create_dir_all(&kit).unwrap();
    for file in ["PawnIO.sys", "PawnIOLib.dll", "IntelMSR.bin"] {
        fs::write(kit.join(file), b"user file").unwrap();
    }
    fs::write(
        root.join("config.toml"),
        b"[kernel_sensors]\nauto_enable=false",
    )
    .unwrap();
    for item in [Verified(classic), signed] {
        let result = commit_release(
            root,
            &item,
            |s| {
                let file = File::open(dir.join(&s.0.asset_name))?;
                download::stream_asset(file, root, &s.0, &mut |_| Ok(()))
            },
            || false,
            |overwrite_driver| {
                assert!(!overwrite_driver);
                Ok(())
            },
        )
        .unwrap();
        assert!(matches!(result, UpdateState::ReadyToRestart { .. }));
        cleanup_old_artifacts(root);
        assert_eq!(
            root.join("redist/PawnIO_setup.exe").is_file(),
            item.0.asset_name.ends_with("-full.zip")
        );
        for file in ["PawnIO.sys", "PawnIOLib.dll", "IntelMSR.bin"] {
            assert_eq!(fs::read(kit.join(file)).unwrap(), b"user file");
        }
        assert_eq!(
            fs::read(root.join("config.toml")).unwrap(),
            b"[kernel_sensors]\nauto_enable=false"
        );
    }
    for (name, _) in diag_model::PAWNIO_MODULES {
        assert!(kit.join(name).is_file());
    }
    assert!(kit.join("COPYING-Modules.txt").is_file());
    assert!(kit.join("THIRD_PARTY_NOTICES.md").is_file());
    assert!(kit.join("PawnIO.Modules-0.2.12-source.zip").is_file());
}

#[test]
fn verify_wrapped_raw_signature_with_whitespace_inside_the_signature() {
    let key = ephemeral();
    for n in 0u32..2048 {
        let data = n.to_le_bytes();
        let signature = key.sign(&data).to_bytes();
        if signature[0].is_ascii_whitespace() || signature[63].is_ascii_whitespace() {
            let mut wrapped = signature.to_vec();
            wrapped.extend_from_slice(b"\r\n");
            manifest::verify_manifest_signature(&data, &wrapped, &key.verifying_key()).unwrap();
            return;
        }
    }
    panic!("did not generate an edge-case signature");
}
