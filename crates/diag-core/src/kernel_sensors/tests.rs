use super::*;
use crate::{AppConfig, PortablePaths};
use std::{marker::PhantomData, rc::Rc, sync::atomic::AtomicUsize};

#[derive(Default)]
struct Log {
    polls: AtomicUsize,
    cpu_polls: AtomicUsize,
    closes: AtomicUsize,
    drops: AtomicUsize,
    attached: AtomicBool,
    device_failed: AtomicBool,
    game_running: AtomicBool,
    fail_close: AtomicBool,
}

// Deliberately !Send, as a future FFI implementation may have thread affinity.
struct Fake {
    log: Arc<Log>,
    owner: thread::ThreadId,
    marker: PhantomData<Rc<()>>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        assert_eq!(self.owner, thread::current().id());
        self.log.drops.fetch_add(1, Ordering::Release);
    }
}

impl worker::Session for Fake {
    fn poll_cpu(&mut self, _: &CpuTopologyMap) -> Option<CpuDiagTelemetry> {
        self.log.cpu_polls.fetch_add(1, Ordering::Relaxed);
        Some(CpuDiagTelemetry {
            pkg_temp_c: Some(51.),
            ..Default::default()
        })
    }
    fn status(&self) -> PawnioStatus {
        if self.log.attached.load(Ordering::Acquire) {
            PawnioStatus::ActiveAttached
        } else {
            PawnioStatus::ActiveManaged
        }
    }

    fn refresh_advisory(&mut self) -> PawnioStatus {
        assert_eq!(self.owner, thread::current().id());
        if self.log.device_failed.load(Ordering::Acquire) {
            PawnioStatus::LoadFailed {
                reason: "PawnIO:DeviceLost".into(),
            }
        } else {
            self.status()
        }
    }

    fn advisory(&self) -> PawnioAdvisory {
        PawnioAdvisory {
            detected_anti_cheats: if self.log.game_running.load(Ordering::Acquire) {
                vec!["vgk".into()]
            } else {
                vec![]
            },
            ..Default::default()
        }
    }

    fn poll(&mut self) -> KernelSensorSnapshot {
        self.log.polls.fetch_add(1, Ordering::AcqRel);
        KernelSensorSnapshot {
            status: self.refresh_advisory(),
            advisory: self.advisory(),
            cpu_package_temp_c: Some(48.),
            ..Default::default()
        }
    }

    fn close(&mut self) -> Result<(), String> {
        assert_eq!(self.owner, thread::current().id());
        self.log.closes.fetch_add(1, Ordering::AcqRel);
        if self.log.fail_close.load(Ordering::Acquire) {
            return Err("StopFailed".into());
        }
        Ok(())
    }
}

fn controller() -> DiagController {
    DiagController::new(AppConfig::default(), PortablePaths::new("unused"))
}

fn fake() -> (DiagController, Arc<Log>) {
    let ctrl = controller();
    let log = Arc::new(Log::default());
    let record = log.clone();
    lock(&ctrl.sensors.slot).worker = Some(
        Worker::start(
            ctrl.sensors.events.clone(),
            false,
            Duration::from_millis(20),
            move |warnings| {
                if record.game_running.load(Ordering::Acquire) {
                    warnings.detected_anti_cheats.push("vgk".into());
                }
                Ok(Fake {
                    log: record.clone(),
                    owner: thread::current().id(),
                    marker: PhantomData,
                })
            },
        )
        .unwrap(),
    );
    (ctrl, log)
}

#[test]
fn disabled_controller_stays_dormant_even_if_refresh_is_requested() {
    let mut ctrl = controller();
    ctrl.config.kernel_sensors.auto_enable = true;
    ctrl.set_kernel_sensor_polling(true).unwrap();
    ctrl.request_kernel_sensor_poll().unwrap();
    assert!(ctrl.poll_kernel_sensors_now().is_none());
    assert_eq!(
        ctrl.set_pawnio_enabled(false).unwrap(),
        PawnioStatus::Disabled
    );
    assert!(lock(&ctrl.sensors.slot).worker.is_none());
}

#[test]
fn cpu_path_never_opens_a_driver_and_does_not_query_the_sensor_tree() {
    let (ctrl, log) = fake();
    let map = Arc::new(CpuTopologyMap::default());
    assert_eq!(ctrl.sensors.cpu_sample(&map).unwrap(), None);
    ctrl.set_pawnio_enabled(true).unwrap();
    assert_eq!(
        ctrl.sensors.cpu_sample(&map).unwrap().unwrap().pkg_temp_c,
        Some(51.)
    );
    assert_eq!(log.polls.load(Ordering::Acquire), 0);
    ctrl.set_pawnio_enabled(false).unwrap();
    assert_eq!(ctrl.sensors.cpu_sample(&map).unwrap(), None);
    assert_eq!(log.cpu_polls.load(Ordering::Relaxed), 1);
}

#[test]
fn expired_watchdog_sample_is_dropped_before_native_io() {
    let (ctrl, log) = fake();
    ctrl.set_pawnio_enabled(true).unwrap();
    let (tx, rx) = bounded(1);
    let queued = Instant::now() - Duration::from_secs(1);
    lock(&ctrl.sensors.slot)
        .worker
        .as_ref()
        .unwrap()
        .send(Command::Cpu(
            Arc::new(CpuTopologyMap::default()),
            queued,
            tx,
        ))
        .unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
    assert_eq!(log.cpu_polls.load(Ordering::Relaxed), 0);
    ctrl.set_pawnio_enabled(false).unwrap();
    assert_eq!(log.closes.load(Ordering::Acquire), 1);
}

#[test]
fn priming_does_not_publish_a_previous_interval_but_still_reports_device_loss() {
    let (ctrl, log) = fake();
    let rx = ctrl.kernel_sensor_events();
    ctrl.sensors.prime_monitor();
    assert_eq!(log.polls.load(Ordering::Acquire), 0);
    ctrl.set_pawnio_enabled(true).unwrap();
    assert!(matches!(
        rx.try_recv(),
        Ok(DiagEvent::KernelSensorStatusChanged(
            PawnioStatus::ActiveManaged
        ))
    ));
    ctrl.sensors.prime_monitor();
    assert_eq!(log.polls.load(Ordering::Acquire), 1);
    assert!(rx.is_empty());
    assert!(ctrl.sensors.monitor_sample().is_some());
    assert!(matches!(
        rx.try_recv(),
        Ok(DiagEvent::KernelSensorSample(_))
    ));
    log.device_failed.store(true, Ordering::Release);
    ctrl.sensors.prime_monitor();
    assert!(matches!(
        rx.try_recv(),
        Ok(DiagEvent::KernelSensorStatusChanged(
            PawnioStatus::LoadFailed { .. }
        ))
    ));
    assert_eq!(log.closes.load(Ordering::Acquire), 1);
}

#[test]
fn slow_minimized_view_does_not_accumulate_monitor_previews() {
    let (ctrl, _log) = fake();
    let rx = ctrl.kernel_sensor_events();
    ctrl.set_pawnio_enabled(true).unwrap();
    for _ in 0..30 {
        assert!(ctrl.sensors.monitor_sample().is_some());
    }
    assert!(rx.len() <= 2);
    ctrl.set_pawnio_enabled(false).unwrap();
    assert!(matches!(
        rx.try_iter().last(),
        Some(DiagEvent::KernelSensorStatusChanged(PawnioStatus::Disabled))
    ));
}

#[test]
fn manual_read_and_synchronous_shutdown_broadcast_to_every_subscriber() {
    let (ctrl, log) = fake();
    let subscribers = [
        ctrl.kernel_sensor_events(),
        ctrl.clone().kernel_sensor_events(),
    ];
    assert_eq!(
        ctrl.set_pawnio_enabled(true).unwrap(),
        PawnioStatus::ActiveManaged
    );
    assert_eq!(log.polls.load(Ordering::Acquire), 0);
    assert_eq!(
        ctrl.poll_kernel_sensors_now().unwrap().cpu_package_temp_c,
        Some(48.)
    );
    assert_eq!(
        ctrl.set_pawnio_enabled(false).unwrap(),
        PawnioStatus::Disabled
    );
    assert_eq!(log.closes.load(Ordering::Acquire), 1);
    assert!(ctrl.poll_kernel_sensors_now().is_none());
    for rx in subscribers {
        assert!(matches!(
            rx.try_recv(),
            Ok(DiagEvent::KernelSensorStatusChanged(
                PawnioStatus::ActiveManaged
            ))
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(DiagEvent::KernelSensorSample(_))
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(DiagEvent::KernelSensorStatusChanged(PawnioStatus::Disabled))
        ));
    }
}

#[test]
fn startup_honors_opt_out_and_warn_only_does_not_block_activation_or_sampling() {
    let (mut ctrl, log) = fake();
    ctrl.config.kernel_sensors.auto_enable = false;
    assert!(!ctrl.request_pawnio_startup().unwrap());
    assert_eq!(ctrl.pawnio_status(), PawnioStatus::Disabled);
    let rx = ctrl.kernel_sensor_events();
    ctrl.config.kernel_sensors.auto_enable = true;
    log.game_running.store(true, Ordering::Release);
    assert!(ctrl.request_pawnio_startup().unwrap());
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(3)),
        Ok(DiagEvent::KernelSensorStatusChanged(
            PawnioStatus::ActiveManaged
        ))
    ));
    assert_eq!(ctrl.pawnio_advisory().detected_anti_cheats, ["vgk"]);
    assert_eq!(
        ctrl.poll_kernel_sensors_now()
            .unwrap()
            .advisory
            .detected_anti_cheats,
        ["vgk"]
    );
    log.game_running.store(false, Ordering::Release);
    assert!(ctrl.poll_kernel_sensors_now().unwrap().status.is_active());
    assert!(ctrl.pawnio_advisory().detected_anti_cheats.is_empty());
    assert_eq!(log.closes.load(Ordering::Acquire), 0);
    ctrl.set_pawnio_enabled(false).unwrap();
    log.game_running.store(true, Ordering::Release);
    assert!(ctrl.set_pawnio_enabled(true).unwrap().is_active());
    assert_eq!(ctrl.pawnio_advisory().detected_anti_cheats, ["vgk"]);
}

#[test]
fn startup_reports_installer_or_elevation_without_executing_an_external_process() {
    for expected in [
        PawnioStatus::BundledInstallerReady,
        PawnioStatus::RequiresElevation,
        PawnioStatus::MissingPawnIoDriver,
    ] {
        let ctrl = controller();
        let result = expected.clone();
        lock(&ctrl.sensors.slot).worker = Some(
            Worker::start::<Fake>(
                ctrl.sensors.events.clone(),
                false,
                Duration::from_secs(1),
                move |_| Err(result.clone()),
            )
            .unwrap(),
        );
        let rx = ctrl.kernel_sensor_events();
        assert!(ctrl.request_pawnio_startup().unwrap());
        assert!(
            matches!(rx.recv_timeout(Duration::from_secs(3)),Ok(DiagEvent::KernelSensorStatusChanged(status)) if status==expected)
        );
        assert!(ctrl.poll_kernel_sensors_now().is_none());
    }
}

#[test]
fn polling_emits_periodic_samples_then_last_owner_joins_shutdown() {
    let (ctrl, log) = fake();
    let rx = ctrl.kernel_sensor_events();
    ctrl.set_kernel_sensor_polling(true).unwrap();
    ctrl.request_pawnio_enabled(true).unwrap();
    let wait = || rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(matches!(
        wait(),
        DiagEvent::KernelSensorStatusChanged(PawnioStatus::ActiveManaged)
    ));
    assert!(matches!(wait(), DiagEvent::KernelSensorSample(_)));
    assert!(matches!(wait(), DiagEvent::KernelSensorSample(_)));
    drop(ctrl);
    assert_eq!(log.closes.load(Ordering::Acquire), 1);
}

#[test]
fn device_loss_while_sensor_polling_is_paused_does_not_reopen() {
    let (ctrl, log) = fake();
    let rx = ctrl.kernel_sensor_events();
    ctrl.set_pawnio_enabled(true).unwrap();
    log.device_failed.store(true, Ordering::Release);
    rx.try_recv().unwrap();
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(4)),
        Ok(DiagEvent::KernelSensorStatusChanged(
            PawnioStatus::LoadFailed { .. }
        ))
    ));
    log.device_failed.store(false, Ordering::Release);
    assert!(ctrl.poll_kernel_sensors_now().is_none());
    assert_eq!(log.polls.load(Ordering::Acquire), 0);
    assert_eq!(log.closes.load(Ordering::Acquire), 1);
}

#[test]
fn device_loss_during_manual_poll_discards_even_a_populated_sample() {
    let (ctrl, log) = fake();
    ctrl.set_pawnio_enabled(true).unwrap();
    log.device_failed.store(true, Ordering::Release);
    assert!(ctrl.poll_kernel_sensors_now().is_none());
    assert!(matches!(
        ctrl.pawnio_status(),
        PawnioStatus::LoadFailed { .. }
    ));
    assert_eq!(log.closes.load(Ordering::Acquire), 1);
}

#[test]
fn cleanup_failure_is_visible_to_cli_and_ui() {
    let (ctrl, log) = fake();
    ctrl.set_pawnio_enabled(true).unwrap();
    log.fail_close.store(true, Ordering::Release);
    assert_eq!(
        ctrl.set_pawnio_enabled(false).unwrap_err().to_string(),
        "StopFailed"
    );
    assert!(matches!(
        ctrl.pawnio_status(),
        PawnioStatus::LoadFailed { .. }
    ));
}

#[test]
fn update_gate_joins_worker_before_scm_and_blocks_reactivation_across_clones() {
    let (ctrl, log) = fake();
    let other = ctrl.clone();
    ctrl.set_pawnio_enabled(true).unwrap();
    ctrl.set_kernel_sensor_polling(true).unwrap();
    let verify = log.clone();
    ctrl.sensors
        .prepare(Duration::from_secs(2), move |was_active| {
            assert!(was_active);
            assert_eq!(verify.closes.load(Ordering::Acquire), 1);
            assert_eq!(verify.drops.load(Ordering::Acquire), 1);
            Ok(())
        })
        .unwrap();
    assert_eq!(ctrl.pawnio_status(), PawnioStatus::Disabled);
    assert!(lock(&ctrl.sensors.slot).worker.is_none());
    assert!(other.request_pawnio_enabled(true).is_err());
    assert!(other.set_kernel_sensor_polling(true).is_err());
    assert!(other.poll_kernel_sensors_now().is_none());
    assert!(other.prepare_sensors_for_update(false).is_err());
    ctrl.resume_sensors_after_failed_update();
    assert!(!lock(&other.sensors.slot).updating);
    assert_eq!(log.closes.load(Ordering::Acquire), 1);
}

#[test]
fn attached_update_closes_the_library_then_refuses_local_image_without_reactivation() {
    use std::path::Path;
    let (ctrl, log) = fake();
    log.attached.store(true, Ordering::Release);
    assert_eq!(
        ctrl.set_pawnio_enabled(true).unwrap(),
        PawnioStatus::ActiveAttached
    );
    let verify = log.clone();
    let err = ctrl
        .sensors
        .prepare(Duration::from_secs(2), move |active| {
            assert!(active);
            assert_eq!(verify.closes.load(Ordering::Acquire), 1);
            assert_eq!(verify.drops.load(Ordering::Acquire), 1);
            update::check_service(
                Some(Path::new(r"C:\test\drivers\pawnio\PawnIO.sys")),
                Path::new(r"C:\Test"),
            )
        })
        .unwrap_err();
    assert!(err.to_string().contains("AbortSharedInUse"));
    assert_eq!(ctrl.pawnio_status(), PawnioStatus::Disabled);
    assert!(lock(&ctrl.sensors.slot).worker.is_none());
}

#[test]
fn update_gate_rejects_native_close_failure_before_inspecting_shared_service() {
    let (ctrl, log) = fake();
    ctrl.set_pawnio_enabled(true).unwrap();
    log.fail_close.store(true, Ordering::Release);
    let err = ctrl
        .sensors
        .prepare(Duration::from_secs(2), |_| {
            panic!("no shared query after a close error")
        })
        .unwrap_err();
    assert_eq!(err.to_string(), "StopFailed");
    assert_eq!(log.closes.load(Ordering::Acquire), 1);
    assert!(matches!(
        ctrl.pawnio_status(),
        PawnioStatus::LoadFailed { .. }
    ));
    assert!(!lock(&ctrl.sensors.slot).updating);
}

#[test]
fn dormant_update_still_rejects_an_unsafe_shared_driver_and_does_not_load_any_session() {
    let ctrl = controller();
    let err = ctrl
        .sensors
        .prepare(Duration::from_secs(2), |managed| {
            assert!(!managed);
            Err(io::Error::other("PawnIO:AbortSharedInUse"))
        })
        .unwrap_err();
    assert!(err.to_string().contains("AbortSharedInUse"));
    assert!(lock(&ctrl.sensors.slot).worker.is_none());
    ctrl.prepare_sensors_for_update(false).unwrap();
    ctrl.resume_sensors_after_failed_update();
    assert!(lock(&ctrl.sensors.slot).worker.is_none());
}

#[test]
fn slow_service_query_cannot_release_update_gate_until_it_has_actually_returned() {
    let ctrl = controller();
    let (release, rx) = bounded(1);
    let err = ctrl
        .sensors
        .prepare(Duration::from_millis(30), move |_| {
            rx.recv().unwrap();
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert!(lock(&ctrl.sensors.slot).updating);
    assert!(ctrl.request_pawnio_enabled(true).is_err());
    release.send(()).unwrap();
    let started = Instant::now();
    while lock(&ctrl.sensors.slot).updating {
        assert!(started.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(5));
    }
}
