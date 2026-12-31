//! Exercise the production ordering without contacting the SCM or mapping a DLL.
use super::*;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Default)]
struct Fake {
    log: Rc<RefCell<Vec<&'static str>>>,
    fail: &'static [&'static str],
}

impl Fake {
    fn call(&self, action: &'static str) -> Result<(), String> {
        self.log.borrow_mut().push(action);
        if self.fail.contains(&action) {
            Err(action.to_owned())
        } else {
            Ok(())
        }
    }

    fn open(&self, managed: bool) -> Result<Activation<Self, Self>, PawnioStatus> {
        Activation::open(
            &mut PawnioAdvisory::default(),
            PawnioAdvisory::default,
            || {
                self.call("verify").map_err(failed)?;
                let driver = if managed {
                    self.call("create").map_err(failed)?;
                    Some(self.clone())
                } else {
                    None
                };
                Ok((driver, self.clone()))
            },
        )
    }
}

impl Control for Fake {
    fn start(&self) -> Result<Start, String> {
        self.call("start")?;
        Ok(if self.fail.contains(&"1056") {
            Start::StartedByPeer
        } else {
            Start::Owned
        })
    }
    fn reopen_shared(self) -> Result<(), String> {
        self.call("reopen-query-only")
    }
    fn stop(&self) -> Result<(), String> {
        self.call("stop")
    }
    fn delete(&self) -> Result<(), String> {
        self.call("delete")
    }
}

#[test]
fn creator_losing_start_race_never_stops_or_deletes_the_peer() {
    for failure in [
        &["1056"][..],
        &["1056", "reopen-query-only"],
        &["1056", "connect"],
    ] {
        let fake = Fake {
            fail: failure,
            ..Default::default()
        };
        let result = fake.open(true);
        if failure.len() == 1 {
            let session = result.unwrap();
            assert_eq!(session.status, PawnioStatus::ActiveAttached);
            drop(session);
        } else {
            assert!(result.is_err());
        }
        let actions = fake.log.borrow();
        assert!(actions.starts_with(&["verify", "create", "start", "reopen-query-only"]));
        assert!(actions.ends_with(&["disconnect"]));
        assert!(!actions.contains(&"stop") && !actions.contains(&"delete"));
    }
}

impl Connection for Fake {
    fn connect(&mut self) -> Result<(), String> {
        self.call("connect")
    }
    fn disconnect(&mut self) -> Result<(), String> {
        self.call("disconnect")
    }
}

#[test]
fn warn_only_reports_games_and_never_owns_or_stops_their_services() {
    for name in MONITORED_SERVICES {
        assert_eq!(detect(|s| Ok(s == name)).detected_anti_cheats, [name]);
    }
    let mut warnings = PawnioAdvisory::default();
    let fake = Fake::default();
    let attached = Activation::<Fake, Fake>::open(
        &mut warnings,
        || {
            detect(|name| match name {
                "vgk" | "EasyAntiCheat" | "BEService" | "FACEIT" => Ok(true),
                "vgc" => Err("denied".into()),
                _ => Ok(false),
            })
        },
        || Ok((None, fake.clone())),
    )
    .unwrap();
    assert!(attached.status.is_active());
    assert_eq!(
        warnings.detected_anti_cheats,
        ["vgk", "EasyAntiCheat", "BEService", "FACEIT"]
    );
    assert!(
        warnings
            .detection_error
            .as_deref()
            .is_some_and(|why| why.contains("vgc") && why.contains("denied"))
    );
    drop(attached);
    assert_eq!(&*fake.log.borrow(), &["connect", "disconnect"]);
}

#[test]
fn absent_driver_files_do_not_create_a_service() {
    let status = Activation::<Fake, Fake>::open(
        &mut PawnioAdvisory::default(),
        PawnioAdvisory::default,
        || Err(PawnioStatus::DriverFilesMissing),
    )
    .err();
    assert_eq!(status, Some(PawnioStatus::DriverFilesMissing));
}

#[test]
fn endpoint_probe_closes_without_starting_services_even_on_failure() {
    for fail in [false, true] {
        let mut probe = Fake {
            fail: if fail { &["connect"] } else { &[] },
            ..Default::default()
        };
        assert_eq!(probe_connection(&mut probe).is_err(), fail);
        assert_eq!(&*probe.log.borrow(), &["connect", "disconnect"]);
    }
    assert_eq!(
        failed("PawnIO:Open:0x80070005".into()),
        PawnioStatus::RequiresElevation
    );
    assert!(matches!(
        failed("PawnIO:Open:0x80070002".into()),
        PawnioStatus::LoadFailed { .. }
    ));
}

#[test]
fn attached_session_closes_only_its_own_connection() {
    let fake = Fake::default();
    let session = fake.open(false).unwrap();
    assert_eq!(session.status, PawnioStatus::ActiveAttached);
    drop(session);
    assert_eq!(&*fake.log.borrow(), &["verify", "connect", "disconnect"]);
}

#[test]
fn managed_session_disconnects_before_stop_and_delete_exactly_once() {
    for manual in [true, false] {
        let fake = Fake::default();
        let mut session = fake.open(true).unwrap();
        assert_eq!(session.status, PawnioStatus::ActiveManaged);
        if manual {
            session.shutdown().unwrap();
            session.shutdown().unwrap();
            assert_eq!(session.status, PawnioStatus::Disabled);
        }
        drop(session);
        assert_eq!(
            &*fake.log.borrow(),
            &[
                "verify",
                "create",
                "start",
                "connect",
                "disconnect",
                "stop",
                "delete"
            ]
        );
    }
}

#[test]
fn ownership_begins_only_after_create_and_covers_failed_start_and_open() {
    for errors in [&["create"][..], &["start"], &["connect"]] {
        let fake = Fake {
            fail: errors,
            ..Default::default()
        };
        assert_eq!(fake.open(true).err(), Some(failed(errors[0].into())));
        if errors[0] == "create" {
            assert_eq!(&*fake.log.borrow(), &["verify", "create"]);
        } else {
            assert!(
                fake.log
                    .borrow()
                    .ends_with(&["disconnect", "stop", "delete"])
            );
        }
    }
}

#[test]
fn managed_teardown_reports_every_failure_including_delete() {
    let fake = Fake {
        fail: &["disconnect", "stop", "delete"],
        ..Default::default()
    };
    let mut session = fake.open(true).unwrap();
    assert_eq!(
        session.shutdown().unwrap_err(),
        "disconnect / stop / delete"
    );
    drop(session);
    assert!(
        fake.log
            .borrow()
            .ends_with(&["disconnect", "stop", "delete"])
    );
}

#[test]
fn warn_only_incomplete_detection_still_uses_normal_managed_lifecycle() {
    let fake = Fake::default();
    let mut warnings = PawnioAdvisory::default();
    let mut session = Activation::open(
        &mut warnings,
        || PawnioAdvisory {
            detection_error: Some("service query denied".into()),
            ..Default::default()
        },
        || Ok((Some(fake.clone()), fake.clone())),
    )
    .unwrap();
    assert_eq!(
        warnings.detection_error.as_deref(),
        Some("service query denied")
    );
    assert_eq!(session.status, PawnioStatus::ActiveManaged);
    assert_eq!(&*fake.log.borrow(), &["start", "connect"]);
    session.shutdown().unwrap();
    assert_eq!(
        &*fake.log.borrow(),
        &["start", "connect", "disconnect", "stop", "delete"]
    );
}
