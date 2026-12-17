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
            || Ok(vec![]),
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
    fn start(&self) -> Result<(), String> {
        self.call("start")
    }
    fn stop(&self) -> Result<(), String> {
        self.call("stop")
    }
    fn delete(&self) -> Result<(), String> {
        self.call("delete")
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
fn running_or_unknown_gates_never_attempt_to_load() {
    let status = Activation::<Fake, Fake>::open(
        || {
            detect(|name| match name {
                "vgk" | "EasyAntiCheat" => Ok(true),
                "vgc" => Err("denied".into()),
                _ => Ok(false),
            })
        },
        || panic!("unsafe activation"),
    )
    .err();
    assert_eq!(
        status,
        Some(PawnioStatus::BlockedByAntiCheat {
            detected: vec!["vgk".into(), "EasyAntiCheat".into()],
        })
    );
    for blocker in BLOCKERS {
        let active = detect(|name| Ok(name == blocker)).unwrap();
        assert_eq!(active, [blocker]);
    }
    let status = Activation::<Fake, Fake>::open(
        || detect(|_| Err("access denied".into())),
        || panic!("incomplete safety query"),
    )
    .err();
    assert_eq!(status, Some(failed("access denied".into())));
}

#[test]
fn absent_driver_files_do_not_create_a_service() {
    let status =
        Activation::<Fake, Fake>::open(|| Ok(vec![]), || Err(PawnioStatus::DriverFilesMissing))
            .err();
    assert_eq!(status, Some(PawnioStatus::DriverFilesMissing));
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
fn changed_gate_before_first_open_and_during_sampling_unloads_owned_driver() {
    let fake = Fake::default();
    let mut checks = 0;
    let status = Activation::open(
        || {
            checks += 1;
            detect(|name| Ok(checks == 3 && name == "vgk"))
        },
        || Ok((Some(fake.clone()), fake.clone())),
    )
    .err();
    let blocked = PawnioStatus::BlockedByAntiCheat {
        detected: vec!["vgk".into()],
    };
    assert_eq!(status, Some(blocked.clone()));
    assert_eq!(
        &*fake.log.borrow(),
        &["start", "disconnect", "stop", "delete"]
    );

    let fake = Fake::default();
    let mut session = fake.open(true).unwrap();
    assert_eq!(session.recheck(|| Ok(vec!["vgk".into()])), blocked);
    assert!(session.connection.is_none());
    assert!(
        fake.log
            .borrow()
            .ends_with(&["disconnect", "stop", "delete"])
    );
}
