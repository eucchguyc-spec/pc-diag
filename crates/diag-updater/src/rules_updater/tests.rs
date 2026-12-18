use super::*;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use std::{collections::VecDeque, fs};

const BASE: u64 = 2026121801;
const V1: u64 = BASE + 1;
const V2: u64 = BASE + 2;
const TAG: &str = r#""verified""#;

fn dir() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap()
}

fn key() -> SigningKey {
    let mut seed = zeroize::Zeroizing::new([0; 32]);
    getrandom::fill(seed.as_mut()).unwrap();
    SigningKey::from_bytes(&seed)
}

fn data(version: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema_version":1,"db_version":version,"entries":[{
            "id":"whea-19","domain":"event","match_criteria":{"event_channel":"System","event_id":19},
            "severity":"warning","title":"WHEA-Logger 19","spec":"Corrected hardware error",
            "causes":["Signal instability"],"check":"Check the System log",
            "source":"curated","needs_review":false,"updated_at":"2026-12-18"
        }]
    })).unwrap()
}

fn url(version: u64) -> String {
    UpdateConfig::default().rules_manifest_url.replace(
        "known-errors-manifest.json",
        &format!("known-errors-{version}.json"),
    )
}

fn manifest(version: u64, payload: &[u8]) -> KnownErrorsManifest {
    KnownErrorsManifest {
        schema_version: 1,
        kind: "known-errors-db".into(),
        db_version: version,
        min_app_version: crate::VERSION.into(),
        size_bytes: payload.len() as u64,
        sha256: format!("{:x}", Sha256::digest(payload)),
        download_url: url(version),
    }
}

struct Step {
    url: String,
    validator: Option<String>,
    response: Result<Option<Reply>>,
}

#[derive(Default)]
struct Script(VecDeque<Step>);

impl Script {
    fn push(&mut self, url: String, validator: Option<&str>, response: Result<Option<Reply>>) {
        self.0.push_back(Step {
            url,
            validator: validator.map(str::to_owned),
            response,
        })
    }

    fn pair(&mut self, raw: Vec<u8>, signature: Vec<u8>, validator: Option<&str>) {
        let url = UpdateConfig::default().rules_manifest_url;
        self.push(
            url.clone(),
            validator,
            Ok(Some(Reply {
                bytes: raw,
                etag: Some(TAG.into()),
            })),
        );
        self.push(
            format!("{url}.sig"),
            None,
            Ok(Some(Reply {
                bytes: signature,
                etag: None,
            })),
        );
    }

    fn metadata(&mut self, signer: &SigningKey, m: &KnownErrorsManifest, tag: Option<&str>) {
        let bytes = serde_json::to_vec_pretty(m).unwrap();
        let signature = signer.sign(&bytes).to_bytes().to_vec();
        self.pair(bytes, signature, tag);
    }

    fn payload(&mut self, version: u64, bytes: Vec<u8>) {
        self.push(url(version), None, Ok(Some(Reply { bytes, etag: None })));
    }

    fn complete(&mut self, signer: &SigningKey, version: u64) {
        let bytes = data(version);
        self.metadata(signer, &manifest(version, &bytes), None);
        self.payload(version, bytes);
    }

    fn run(
        &mut self,
        root: &Path,
        key: &SigningKey,
        current: u64,
        etag: Option<&str>,
    ) -> Result<RulesUpdateOutcome> {
        let r = update(
            self,
            &UpdateConfig::default(),
            root,
            current,
            &mut etag.map(str::to_owned),
            &AtomicBool::new(false),
            &key.verifying_key(),
        );
        assert!(self.0.is_empty(), "expected a missing request");
        r
    }
}

impl Fetch for Script {
    fn get(&mut self, url: &str, etag: Option<&str>, _limit: u64) -> Result<Option<Reply>> {
        let next = self.0.pop_front().expect("unexpected network call");
        assert_eq!(next.url, url);
        assert_eq!(next.validator.as_deref(), etag);
        next.response
    }
}

fn cache_snapshot(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fs::read_dir(root.join("data"))
        .unwrap()
        .map(|entry| {
            let e = entry.unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn prime(root: &Path, key: &SigningKey) {
    let mut script = Script::default();
    script.complete(key, V1);
    assert!(matches!(
        script.run(root, key, BASE, None).unwrap(),
        RulesUpdateOutcome::Updated {
            persisted_to_disk: true,
            ..
        }
    ));
}

#[test]
fn stable_rules_require_fields_and_reject_executable_fields_at_all_depths() {
    let baseline =
        parse_and_validate_rules_db(diag_model::BUILTIN_KNOWN_ERRORS_JSON.as_bytes()).unwrap();
    assert_eq!(baseline, diag_model::builtin_known_errors());
    let value: Value = serde_json::from_slice(&data(BASE)).unwrap();
    let invalid =
        |v: &Value| assert!(parse_and_validate_rules_db(&serde_json::to_vec(v).unwrap()).is_err());
    for path in ["", "/entries/0", "/entries/0/match_criteria"] {
        for field in ["cmd", "script", "exec", "shell", "Shell", "extension"] {
            let mut v = value.clone();
            v.pointer_mut(path).unwrap()[field] = json!("forbidden");
            invalid(&v);
        }
    }
    for field in value["entries"][0].as_object().unwrap().keys() {
        let mut v = value.clone();
        v["entries"][0].as_object_mut().unwrap().remove(field);
        invalid(&v);
    }
    for code in [
        "0x",
        "",
        "0x123456789",
        "0x+1",
        "0xZZ",
        "0X42",
        "124",
        "0x124 ",
    ] {
        let mut v = value.clone();
        v["entries"][0]["match_criteria"] = json!({"bugcheck_code":code});
        invalid(&v);
    }
    for version in [0, 1, 2026022901, 2026121800, 2026131801, u64::MAX] {
        assert!(parse_and_validate_rules_db(&data(version)).is_err());
    }
    assert_eq!(parse_rule_code("0x1A"), Some(26));
    let mut v = value.clone();
    v["entries"][0]["match_criteria"] = json!({});
    invalid(&v);
    let mut v = value.clone();
    v["entries"][0]["spec"] = json!("x".repeat(4097));
    invalid(&v);
    let mut v = value.clone();
    v["entries"]
        .as_array_mut()
        .unwrap()
        .push(value["entries"][0].clone());
    invalid(&v);
    let duplicate = String::from_utf8(data(V1))
        .unwrap()
        .replace(r#""title":"#, r#""title":"other","title":"#);
    assert!(parse_and_validate_rules_db(duplicate.as_bytes()).is_err());
}

#[test]
fn signature_identity_version_size_and_hash_fail_closed_without_touching_good_cache() {
    let folder = dir();
    let root = folder.path();
    let signer = key();
    prime(root, &signer);
    let snapshot = cache_snapshot(root);
    let bytes = data(V2);
    let good = manifest(V2, &bytes);
    for m in [
        KnownErrorsManifest {
            kind: "app".into(),
            ..good.clone()
        },
        KnownErrorsManifest {
            schema_version: 0,
            ..good.clone()
        },
        KnownErrorsManifest {
            db_version: BASE,
            download_url: url(BASE),
            ..good.clone()
        },
        KnownErrorsManifest {
            sha256: "A".repeat(64),
            ..good.clone()
        },
        KnownErrorsManifest {
            size_bytes: MAX_RULES_BYTES + 1,
            ..good.clone()
        },
        KnownErrorsManifest {
            min_app_version: "".into(),
            ..good.clone()
        },
        KnownErrorsManifest {
            download_url: url(V2).replace("github.io", "github.io.evil.example"),
            ..good.clone()
        },
        KnownErrorsManifest {
            download_url: url(V2).replace("https:", "http:"),
            ..good.clone()
        },
        KnownErrorsManifest {
            download_url: url(V2).replace("rules/", "rules/%2e%2e/"),
            ..good.clone()
        },
        KnownErrorsManifest {
            download_url: url(V1),
            ..good.clone()
        },
    ] {
        let mut script = Script::default();
        script.metadata(&signer, &m, None);
        assert!(script.run(root, &signer, V1, None).is_err());
        assert_eq!(cache_snapshot(root), snapshot);
    }
    for m in [
        KnownErrorsManifest {
            schema_version: 2,
            ..good.clone()
        },
        KnownErrorsManifest {
            min_app_version: "999.0.0".into(),
            ..good.clone()
        },
    ] {
        let mut script = Script::default();
        script.metadata(&signer, &m, None);
        assert!(matches!(
            script.run(root, &signer, V1, None),
            Ok(RulesUpdateOutcome::SkippedIncompatible { .. })
        ));
    }
    let mut raw = serde_json::to_vec(&good).unwrap();
    let mut script = Script::default();
    let sig = signer.sign(&raw).to_bytes().to_vec();
    raw.push(b' ');
    script.pair(raw, sig, None);
    assert!(matches!(
        script.run(root, &signer, V1, None),
        Err(Error::Signature)
    ));
    script.metadata(&key(), &good, None);
    assert!(matches!(
        script.run(root, &signer, V1, None),
        Err(Error::Signature)
    ));
    let mut changed = bytes.clone();
    changed[5] ^= 1;
    script.metadata(&signer, &good, None);
    script.payload(V2, changed);
    assert!(matches!(
        script.run(root, &signer, V1, None),
        Err(Error::Hash)
    ));
    script.metadata(&signer, &good, None);
    script.payload(V2, vec![0; 4]);
    assert!(matches!(
        script.run(root, &signer, V1, None),
        Err(Error::Size)
    ));
    for payload in [data(BASE), br#"{"entries":[]}"#.to_vec()] {
        script.metadata(&signer, &manifest(V2, &payload), None);
        script.payload(V2, payload);
        assert!(script.run(root, &signer, V1, None).is_err());
    }
    assert_eq!(cache_snapshot(root), snapshot);
}

#[test]
fn conditional_get_is_manifest_only_and_404_refreshes_exactly_once_without_etag() {
    let folder = dir();
    let root = folder.path();
    let signer = key();
    let mut script = Script::default();
    let endpoint = UpdateConfig::default().rules_manifest_url;
    script.push(endpoint.clone(), Some(TAG), Ok(None));
    assert!(matches!(
        script.run(root, &signer, BASE, Some(TAG)),
        Ok(RulesUpdateOutcome::NotModified)
    ));
    script.push(endpoint, None, Ok(None));
    assert!(matches!(
        script.run(root, &signer, BASE, Some("x\r\nBreak: no")),
        Err(Error::Http(304))
    ));
    script.metadata(&signer, &manifest(BASE, &data(BASE)), None);
    assert!(matches!(
        script.run(root, &signer, BASE, None),
        Ok(RulesUpdateOutcome::UpToDate)
    ));
    assert!(!root.join("data").exists());
    script.metadata(&signer, &manifest(V1, &data(V1)), Some(TAG));
    script.push(url(V1), None, Err(Error::Http(404)));
    script.complete(&signer, V2);
    let RulesUpdateOutcome::Updated {
        manifest: m,
        db,
        etag,
        persisted_to_disk,
    } = script.run(root, &signer, BASE, Some(TAG)).unwrap()
    else {
        panic!("expected verified DB")
    };
    assert_eq!((m.db_version, db.db_version), (V2, V2));
    assert_eq!(etag.as_deref(), Some(TAG));
    assert!(persisted_to_disk);
    let old = cache_snapshot(root);
    for validator in [Some(TAG), None] {
        script.metadata(&signer, &manifest(V2 + 1, &data(V2 + 1)), validator);
        script.push(url(V2 + 1), None, Err(Error::Http(404)));
    }
    assert!(matches!(
        script.run(root, &signer, V2, Some(TAG)),
        Err(Error::Http(404))
    ));
    assert_eq!(cache_snapshot(root), old);
}

#[test]
fn reload_requires_the_signed_bytes_app_compatibility_and_a_strictly_newer_db() {
    let folder = dir();
    let root = folder.path();
    let signer = key();
    prime(root, &signer);
    let load = || cache::load(root, BASE, &signer.verifying_key());
    let (db, tag) = load().unwrap();
    assert_eq!(db.db_version, V1);
    assert_eq!(tag.as_deref(), Some(TAG));
    assert!(cache::load(root, V1, &signer.verifying_key()).is_err());
    assert!(cache::load(root, BASE, &key().verifying_key()).is_err());
    for file in [
        "known-errors.json",
        "known-errors-manifest.json",
        "known-errors.json.sig",
    ] {
        let p = root.join("data").join(file);
        let old = fs::read(&p).unwrap();
        let mut tampered = old.clone();
        tampered[0] ^= 1;
        fs::write(&p, tampered).unwrap();
        assert!(load().is_err());
        fs::write(p, old).unwrap();
    }
    fs::write(root.join("data/known-errors.etag"), "bad\nX: header").unwrap();
    assert_eq!(load().unwrap().1, None);
}

#[test]
fn protected_directory_is_memory_only_and_crash_residue_does_not_block_future_updates() {
    let folder = dir();
    let signer = key();
    for root in [
        folder.path().join("Program Files"),
        folder.path().join("portable"),
    ] {
        fs::create_dir(&root).unwrap();
        let portable = root.ends_with("portable");
        if portable {
            prime(&root, &signer);
            fs::write(root.join("data/known-errors.etag.tmp"), "untouched").unwrap();
            fs::write(root.join("data/known-errors.json.sig"), [0; 513]).unwrap();
        }
        let mut script = Script::default();
        script.complete(&signer, V2);
        let RulesUpdateOutcome::Updated {
            db,
            persisted_to_disk,
            ..
        } = script.run(&root, &signer, BASE, None).unwrap()
        else {
            panic!("update should be available in memory")
        };
        assert_eq!(persisted_to_disk, portable);
        assert_eq!(db.db_version, V2);
        if portable {
            assert_eq!(
                fs::read(root.join("data/known-errors.etag.tmp")).unwrap(),
                b"untouched"
            );
            assert_eq!(
                cache::load(&root, BASE, &signer.verifying_key())
                    .unwrap()
                    .0
                    .db_version,
                V2
            );
        } else {
            assert!(!root.join("data").exists())
        }
    }
}

#[test]
fn equal_version_validator_survives_304_and_failed_update() {
    let folder = dir();
    let signer = key();
    let mut etag = None;
    let mut script = Script::default();
    script.metadata(&signer, &manifest(BASE, &data(BASE)), None);
    script.push(
        UpdateConfig::default().rules_manifest_url,
        Some(TAG),
        Ok(None),
    );
    script.metadata(&signer, &manifest(V1, &data(V1)), Some(TAG));
    script.payload(V1, b"corrupt".to_vec());
    let mut poll = |tag: &mut Option<String>| {
        update(
            &mut script,
            &UpdateConfig::default(),
            folder.path(),
            BASE,
            tag,
            &AtomicBool::new(false),
            &signer.verifying_key(),
        )
    };
    assert!(matches!(poll(&mut etag), Ok(RulesUpdateOutcome::UpToDate)));
    assert_eq!(etag.as_deref(), Some(TAG));
    assert!(matches!(
        poll(&mut etag),
        Ok(RulesUpdateOutcome::NotModified)
    ));
    assert!(matches!(poll(&mut etag), Err(Error::Size)));
    assert_eq!(etag.as_deref(), Some(TAG));
    assert!(!folder.path().join("data").exists());
}

#[cfg(windows)]
#[test]
fn sharing_violation_on_final_rename_restores_all_signed_sidecars() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    let folder = dir();
    let root = folder.path();
    let signer = key();
    prime(root, &signer);
    let old = cache_snapshot(root);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .open(root.join("data/known-errors.json"))
        .unwrap();
    let mut script = Script::default();
    script.complete(&signer, V2);
    assert!(matches!(
        script.run(root, &signer, V1, None),
        Ok(RulesUpdateOutcome::Updated {
            persisted_to_disk: false,
            ..
        })
    ));
    assert_eq!(cache_snapshot(root), old);
    drop(held);
    assert_eq!(
        cache::load(root, BASE, &signer.verifying_key())
            .unwrap()
            .0
            .db_version,
        V1
    );
    script.complete(&signer, V2);
    assert!(matches!(
        script.run(root, &signer, V1, None),
        Ok(RulesUpdateOutcome::Updated {
            persisted_to_disk: true,
            ..
        })
    ));
    assert_eq!(
        cache::load(root, BASE, &signer.verifying_key())
            .unwrap()
            .0
            .db_version,
        V2
    );
}

#[test]
fn cancellation_disabled_and_invalid_config_make_no_requests_and_newer_disk_wins() {
    let folder = dir();
    let root = folder.path();
    let signer = key();
    let mut script = Script::default();
    assert!(matches!(
        update(
            &mut script,
            &UpdateConfig::default(),
            root,
            BASE,
            &mut None,
            &AtomicBool::new(true),
            &signer.verifying_key()
        ),
        Err(Error::Cancelled)
    ));
    for config in [
        UpdateConfig {
            rules_enabled: false,
            ..UpdateConfig::default()
        },
        UpdateConfig {
            rules_manifest_url: "https://evil.example/known-errors-manifest.json".into(),
            ..UpdateConfig::default()
        },
    ] {
        assert!(offer(&mut script, &config, BASE, None, &signer.verifying_key()).is_err());
    }
    assert!(matches!(
        fetch_upstream_markdown("https://evil.example/"),
        Err(Error::Url)
    ));
    script.complete(&signer, V2);
    script.run(root, &signer, BASE, None).unwrap();
    let old = cache_snapshot(root);
    script.complete(&signer, V1);
    assert!(matches!(
        script.run(root, &signer, BASE, None),
        Err(Error::Changed)
    ));
    assert_eq!(old, cache_snapshot(root));
}
