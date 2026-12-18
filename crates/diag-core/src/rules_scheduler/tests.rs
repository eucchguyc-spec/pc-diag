use super::*;
use crate::AppConfig;
use diag_model::{KnownErrorsManifest, builtin_known_errors};
use std::{sync::Barrier, time::Instant};

#[test]
fn old_config_clamps_only_normal_period_and_failures_back_off() {
    let cfg: AppConfig = toml::from_str("[update]\nrules_check_interval_mins=1").unwrap();
    assert_eq!(cfg.update.rules_check_interval_mins, 30);
    assert_eq!(interval(0, 0), Duration::from_secs(1800));
    assert_eq!(
        [1, 2, 3, 4, 5, 0].map(|failures| interval(360, failures).as_secs() / 60),
        [5, 15, 60, 360, 360, 360]
    );
    let legacy: AppConfig = toml::from_str("[update]\nenabled=false").unwrap();
    assert!(legacy.update.rules_auto_update);
    assert_eq!(legacy.update.rules_startup_delay_secs, 4);
}

#[test]
fn replacing_index_while_readers_hold_snapshots_never_mixes_versions() {
    let ctrl = DiagController::new(AppConfig::default(), PortablePaths::new("unused"));
    let shared = &ctrl.rules().shared;
    let initial = shared.index.read().unwrap().clone();
    let version = initial.db_version();
    let barrier = Barrier::new(5);
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let old = shared.index.read().unwrap().clone();
                barrier.wait();
                for _ in 0..3000 {
                    let view = shared.index.read().unwrap().clone();
                    let rule = view.bugcheck(0x124).unwrap();
                    if view.db_version() != version {
                        assert_eq!(rule.title, view.db_version().to_string());
                    }
                    assert_eq!(old.db_version(), version);
                    assert_eq!(old.bugcheck(0x124), initial.bugcheck(0x124));
                }
            });
        }
        barrier.wait();
        for n in 1..=20 {
            let mut db = builtin_known_errors();
            db.db_version = version + n;
            db.entries
                .iter_mut()
                .find(|r| r.id == "bugcheck-0x00000124")
                .unwrap()
                .title = db.db_version.to_string();
            assert!(shared.install(KnownErrorsIndex::new(db), "memory", true));
        }
    });
    assert!(!shared.install(initial, "disk", false));
    assert_eq!(ctrl.rules_status().db_version, version + 20);
}

#[test]
fn automatic_hot_swap_broadcasts_and_preserves_memory_etag_on_304() {
    let config = UpdateConfig {
        rules_startup_delay_secs: 0,
        ..Default::default()
    };
    let scheduler = RulesScheduler::new(&config);
    let shared = &scheduler.shared;
    let events: Vec<_> = (0..2)
        .map(|_| {
            let (tx, rx) = crossbeam_channel::unbounded();
            lock(&shared.listeners).push(tx);
            rx
        })
        .collect();
    let first = builtin_known_errors_index().db_version();
    let mut n = 0;
    run(shared, &scheduler.rx, &config, None, |current, etag, _| {
        n += 1;
        assert!(
            shared.index.try_write().is_ok(),
            "fetch cannot hold the index lock"
        );
        match n {
            1 => {
                assert_eq!(current, first);
                let mut db = builtin_known_errors();
                db.db_version += 1;
                shared.pending.store(2, Ordering::Release);
                scheduler.wake.try_send(()).unwrap();
                Ok(RulesUpdateOutcome::Updated {
                    manifest: KnownErrorsManifest {
                        db_version: db.db_version,
                        ..Default::default()
                    },
                    db,
                    etag: Some("\"tag\"".into()),
                    persisted_to_disk: false,
                })
            }
            2 => {
                assert_eq!(current, first + 1);
                assert_eq!(etag.as_deref(), Some("\"tag\""));
                assert_eq!(lock(&shared.status).last_outcome, "auto_updated");
                shared.pending.store(2, Ordering::Release);
                scheduler.wake.try_send(()).unwrap();
                Ok(RulesUpdateOutcome::NotModified)
            }
            _ => {
                assert_eq!(lock(&shared.status).last_outcome, "not_modified");
                scheduler.signal_stop();
                Err(diag_updater::Error::Cancelled)
            }
        }
    });
    assert_eq!(n, 3);
    for receiver in events {
        assert!(
            matches!(receiver.try_recv(),Ok(DiagEvent::KnownErrorsDbUpdated{db_version,source,..}) if db_version==first+1&&source=="memory")
        );
        assert!(receiver.is_empty());
    }
    assert!(lock(&shared.status).last_updated_at_utc.is_some());
}

#[test]
fn failed_rules_check_retains_safe_code_until_next_success() {
    use diag_updater::Error;
    assert_eq!(
        failure_code(&Error::Io(io::Error::other("private path or signed URL"))),
        "RulesCheckFailed"
    );
    assert_eq!(
        failure_code(&Error::Rules("untrusted text")),
        "UpdateManifestInvalid"
    );
    assert_eq!(failure_code(&Error::Signature), "UpdateSignatureInvalid");
    assert_eq!(failure_code(&Error::Hash), "UpdateAssetHashMismatch");
    let config = UpdateConfig {
        rules_startup_delay_secs: 0,
        ..Default::default()
    };
    let scheduler = RulesScheduler::new(&config);
    let shared = &scheduler.shared;
    let mut attempts = 0;
    run(shared, &scheduler.rx, &config, None, |_, _, _| {
        attempts += 1;
        let status = lock(&shared.status).clone();
        assert_eq!(status.db_version, builtin_known_errors_index().db_version());
        if attempts == 3 {
            assert_eq!(status.last_outcome, "not_modified");
            assert!(status.last_error.is_none());
            scheduler.signal_stop();
            return Err(Error::Cancelled);
        }
        shared.pending.store(2, Ordering::Release);
        scheduler.wake.try_send(()).unwrap();
        if attempts == 1 {
            return Err(Error::Http(503));
        }
        assert_eq!(status.last_outcome, "failed");
        assert_eq!(status.last_error.as_deref(), Some("UpdateHTTP 503"));
        Ok(RulesUpdateOutcome::NotModified)
    });
    assert_eq!(attempts, 3);
}

#[test]
fn sleeping_worker_and_in_flight_worker_stop_and_join() {
    for enabled in [false, true] {
        let scheduler = RulesScheduler::new(&UpdateConfig {
            rules_auto_update: enabled,
            ..Default::default()
        });
        scheduler
            .start(
                &UpdateConfig {
                    rules_startup_delay_secs: 86400,
                    ..Default::default()
                },
                &PortablePaths::new("missing"),
            )
            .unwrap();
        let started = Instant::now();
        drop(scheduler);
        assert!(started.elapsed() < Duration::from_secs(2));
    }
    let config = UpdateConfig {
        rules_startup_delay_secs: 0,
        ..Default::default()
    };
    let scheduler = RulesScheduler::new(&config);
    let (tx, rx) = crossbeam_channel::bounded(1);
    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            run(
                &scheduler.shared,
                &scheduler.rx,
                &config,
                None,
                |_, _, stop| {
                    tx.send(()).unwrap();
                    while !stop.load(Ordering::Acquire) {
                        thread::park_timeout(Duration::from_millis(5));
                    }
                    Err(diag_updater::Error::Cancelled)
                },
            )
        });
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        scheduler.signal_stop();
        handle.join().unwrap();
    });
    assert!(!scheduler.shared.checking.load(Ordering::Acquire));
}

#[test]
fn toggle_preserves_existing_settings_and_rejects_malformed_file() {
    let dir = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("rules-toggle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let paths = PortablePaths::new(&dir);
    let cfg = paths.config().to_owned();
    std::fs::write(
        &cfg,
        "[update]\nskipped_version='1.2.3'\n[custom]\nkeep=42\n",
    )
    .unwrap();
    let ctrl = DiagController::new(AppConfig::default(), paths);
    ctrl.set_rules_auto_update(false).unwrap();
    let stored = std::fs::read_to_string(&cfg).unwrap();
    assert!(
        stored.contains("keep=42")
            && stored.contains("1.2.3")
            && stored.contains("rules_auto_update = false")
    );
    assert!(!ctrl.rules_status().auto_update_enabled);
    std::fs::write(&cfg, "broken [").unwrap();
    assert!(ctrl.set_rules_auto_update(true).is_err());
    assert!(!ctrl.rules_status().auto_update_enabled);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "broken [");
    std::fs::remove_file(cfg).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
