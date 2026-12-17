use crate::AppConfig;
use crossbeam_channel::Sender;
use diag_model::{ScanStatus, SystemSnapshot};
use std::{io, sync::atomic::AtomicBool};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotModule {
    Events,
    Timeline,
    Storage,
    Gpu,
    Platform,
    Devices,
    Correlation,
}

// Either collector can supply useful evidence independently. Keep failures
// visible both in Snapshot warnings and in the Timeline view.
#[cfg(any(windows, test))]
fn attach_timeline(
    snapshot: &mut SystemSnapshot,
    config: &diag_model::TimelineConfig,
    activity: Option<diag_events::ActivityLog>,
) {
    let mut activity = activity.unwrap_or_else(|| diag_events::ActivityLog {
        channel_warnings: vec!["Activity:Unavailable".into()],
        ..Default::default()
    });
    if snapshot.events.is_none() {
        activity.channel_warnings.push("Events:Unavailable".into());
    }
    snapshot.warnings.extend(
        activity
            .channel_warnings
            .iter()
            .map(|w| format!("Timeline:{w}")),
    );
    snapshot.timeline = Some(diag_events::build_unified_timeline(
        snapshot.lookback_days,
        config,
        activity,
        snapshot.events.as_ref(),
    ));
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskProgress {
    Snapshot {
        module: SnapshotModule,
        finished: bool,
    },
    SurfaceScan {
        drive_index: u32,
        status: ScanStatus,
        bytes_processed: u64,
        bytes_scanned: u64,
        bytes_total: u64,
        temperature_c: Option<i32>,
        elapsed_ms: u64,
    },
}

/// Capture independently of the progress listener. A full bounded channel
/// or a dropped receiver cannot delay the hardware collectors.
/// A config alone never authorizes activating a driver. Use the controller
/// method to include readings from its already-active sensor session.
pub fn collect_full_snapshot(
    config: &AppConfig,
    progress: Option<Sender<TaskProgress>>,
) -> io::Result<SystemSnapshot> {
    collect(
        config,
        false,
        &AtomicBool::new(false),
        #[cfg(windows)]
        None,
        |state| {
            if let Some(sender) = &progress {
                let _ = sender.try_send(state);
            }
        },
    )
}

#[cfg(any(windows, test))]
mod workers {
    use super::*;
    use std::{
        sync::atomic::Ordering,
        thread::{self, Scope, ScopedJoinHandle},
    };

    pub(super) fn check(cancel: &AtomicBool) -> io::Result<()> {
        if cancel.load(Ordering::Acquire) {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "SnapshotCancelled",
            ))
        } else {
            Ok(())
        }
    }

    pub(super) struct Worker<'scope, T> {
        module: SnapshotModule,
        result: io::Result<ScopedJoinHandle<'scope, io::Result<T>>>,
    }

    impl<'scope, T: Send + 'scope> Worker<'scope, T> {
        pub(super) fn start(
            scope: &'scope Scope<'scope, '_>,
            module: SnapshotModule,
            cancel: &'scope AtomicBool,
            emit: &'scope (impl Fn(TaskProgress) + Sync),
            capture: impl FnOnce() -> io::Result<T> + Send + 'scope,
        ) -> Self {
            let result = thread::Builder::new()
                .name(format!("diag-{module:?}"))
                .spawn_scoped(scope, move || {
                    check(cancel)?;
                    emit(TaskProgress::Snapshot {
                        module,
                        finished: false,
                    });
                    let result = capture();
                    emit(TaskProgress::Snapshot {
                        module,
                        finished: true,
                    });
                    result
                });
            Self { module, result }
        }

        pub(super) fn finish(self, warnings: &mut Vec<String>) -> Option<T> {
            let result = self.result.and_then(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|_| Err(io::Error::other("CollectorPanic")))
            });
            match result {
                Ok(value) => Some(value),
                Err(error) => {
                    warnings.push(format!("{:?}:{error}", self.module));
                    None
                }
            }
        }
    }

    #[test]
    fn timeline_recovers_each_independent_evidence_stream() {
        use diag_model::{EventsReport, RawEventRecord};
        let record = |provider: &str, event_id| RawEventRecord {
            channel: Some("System".into()),
            event_record_id: None,
            provider: provider.into(),
            event_id,
            timestamp_utc: chrono::DateTime::UNIX_EPOCH,
            level: 4,
            fields: Default::default(),
            raw_xml: None,
        };
        let events = EventsReport {
            ungrouped_events: vec![record("Display", 4101)],
            ..Default::default()
        };
        let mut snapshot = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 7, Some(events));
        attach_timeline(&mut snapshot, &Default::default(), None);
        let timeline = snapshot.timeline.unwrap();
        assert_eq!(timeline.entries[0].source, "Display 4101");
        assert_eq!(timeline.lookback_days, 7);
        assert_eq!(timeline.channel_warnings, ["Activity:Unavailable"]);

        let mut snapshot = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 30, None);
        let activity = diag_events::ActivityLog {
            records: vec![record("User32", 1074), record("Application Error", 1000)],
            channel_warnings: vec!["Setup:Disabled".into()],
        };
        let config = diag_model::TimelineConfig {
            include_app_crashes: false,
            ..Default::default()
        };
        attach_timeline(&mut snapshot, &config, Some(activity));
        let timeline = snapshot.timeline.unwrap();
        assert_eq!(timeline.entries.len(), 1);
        assert_eq!(timeline.entries[0].source, "User32 1074");
        assert_eq!(
            timeline.channel_warnings,
            ["Events:Unavailable", "Setup:Disabled"]
        );
        assert!(
            snapshot
                .warnings
                .iter()
                .any(|w| w == "Timeline:Setup:Disabled")
        );
    }

    #[test]
    fn one_failed_worker_does_not_hide_another_result() {
        let cancel = AtomicBool::new(false);
        let (tx, rx) = crossbeam_channel::unbounded();
        let emit = |state| tx.send(state).unwrap();
        thread::scope(|scope| {
            let a = Worker::<()>::start(scope, SnapshotModule::Events, &cancel, &emit, || {
                Err(io::Error::other("Unavailable"))
            });
            let b = Worker::start(scope, SnapshotModule::Gpu, &cancel, &emit, || Ok(42));
            let mut warnings = Vec::new();
            assert!(a.finish(&mut warnings).is_none());
            assert_eq!(b.finish(&mut warnings), Some(42));
            assert_eq!(warnings, ["Events:Unavailable"]);
            assert_eq!(rx.try_iter().count(), 4);
        });
        cancel.store(true, Ordering::Release);
        assert_eq!(
            check(&cancel).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
    }
}

#[cfg(windows)]
pub(crate) fn collect(
    config: &AppConfig,
    detailed: bool,
    cancel: &AtomicBool,
    live: Option<(
        &crate::kernel_sensors::Sensors,
        &crate::sensor_tree::TreeMonitor,
        &crate::devices::DeviceMonitor,
    )>,
    emit: impl Fn(TaskProgress) + Sync,
) -> io::Result<SystemSnapshot> {
    use self::{
        SnapshotModule::*,
        workers::{Worker, check},
    };
    use std::time::SystemTime;

    check(cancel)?;
    config.validate()?;
    let days = config.events.lookback_days;
    let mut snapshot = SystemSnapshot::new(SystemTime::now().into(), days, None);
    // Prime only the light PDH rate counters alongside normal inventory.
    let counters = crate::sensor_tree::SnapshotCounters::new();
    let mut volumes = crate::VolumeMap::default();
    std::thread::scope(|scope| {
        let events = Worker::start(scope, Events, cancel, &emit, || {
            if detailed {
                diag_events::scan_detailed(days)
            } else {
                diag_events::scan_for_snapshot(days)
            }
            .map_err(io::Error::other)
        });
        let activity = Worker::start(scope, Timeline, cancel, &emit, || {
            Ok(diag_events::collect_activity(days, &config.timeline))
        });
        let storage = Worker::start(scope, Storage, cancel, &emit, || {
            let drives = diag_storage::list()?;
            check(cancel)?;
            let mut warnings = Vec::new();
            let mapping = crate::volumes::collect(&mut warnings);
            Ok((drives, mapping, warnings))
        });
        let gpu = Worker::start(scope, Gpu, cancel, &emit, || Ok(diag_gpu::collect()));
        let devices = Worker::start(scope, Devices, cancel, &emit, || match live {
            Some((_, _, monitor)) => monitor.capture(),
            None => crate::collect_devices_drivers(),
        });
        let platform = Worker::start(scope, Platform, cancel, &emit, || {
            // BAR detection depends on adapter identity, but can run
            // independently of display probing and vendor telemetry.
            let mut warnings = Vec::new();
            let adapters = diag_gpu::inventory(&mut warnings);
            check(cancel)?;
            let mut platform = diag_platform::collect(&adapters, detailed);
            platform.warnings.extend(warnings);
            Ok(platform)
        });

        let warnings = &mut snapshot.warnings;
        if let Some(report) = events.finish(warnings) {
            snapshot.captured_at_utc = report.captured_at_utc;
            snapshot.events = report.events;
            warnings.extend(report.warnings);
            if let Some(events) = &snapshot.events {
                warnings.extend(
                    events
                        .collection_errors
                        .iter()
                        .chain(&events.summary.permission_warnings)
                        .map(|w| format!("Events:{w}")),
                );
            }
        }
        let activity = activity.finish(warnings);
        if check(cancel).is_ok() {
            attach_timeline(&mut snapshot, &config.timeline, activity);
        }
        let warnings = &mut snapshot.warnings;
        if let Some((drives, mapping, mapping_warnings)) = storage.finish(warnings) {
            warnings.extend(mapping_warnings);
            for drive in &drives {
                warnings.extend(
                    drive
                        .warnings
                        .iter()
                        .map(|w| format!("Storage[{}]:{w}", drive.device_index)),
                );
            }
            snapshot.storage = Some(drives);
            volumes = mapping;
        }
        snapshot.gpu = gpu.finish(warnings);
        if let Some(report) = &snapshot.gpu {
            warnings.extend(report.warnings.iter().map(|w| format!("Gpu:{w}")));
        }
        snapshot.platform = platform.finish(warnings);
        snapshot.devices_drivers = devices.finish(warnings);
        if let Some(report) = &snapshot.devices_drivers {
            warnings.extend(
                report
                    .warnings
                    .iter()
                    .map(|warning| format!("Devices:{warning}")),
            );
        }
        if let Some(report) = &snapshot.platform {
            warnings.extend(
                report
                    .warnings
                    .iter()
                    .chain(&report.permission_warnings)
                    .map(|w| format!("Platform:{w}")),
            );
        }
    });
    check(cancel)?;
    emit(TaskProgress::Snapshot {
        module: Correlation,
        finished: false,
    });
    crate::correlate(&mut snapshot, &volumes);
    // Do not enqueue another native sensor query during shutdown.
    check(cancel)?;
    let mut status = diag_model::PawnioStatus::Disabled;
    if let Some((sensors, tree, _)) = live {
        let before = sensors.identity();
        let sample = sensors.sample();
        let after = sensors.identity();
        if before == after && after.1.is_active() {
            snapshot.kernel_sensors = sample;
        }
        status = after.1;
        snapshot.sensor_tree = tree.latest(sensors).map(|tree| (*tree).clone());
    }
    if snapshot.sensor_tree.is_none() {
        counters.attach(&mut snapshot, status);
    }
    snapshot.warnings.sort();
    snapshot.warnings.dedup();
    check(cancel)?;
    emit(TaskProgress::Snapshot {
        module: Correlation,
        finished: true,
    });
    Ok(snapshot)
}

#[cfg(not(windows))]
pub(crate) fn collect(
    _: &AppConfig,
    _: bool,
    _: &AtomicBool,
    _: impl Fn(TaskProgress) + Sync,
) -> io::Result<SystemSnapshot> {
    Err(io::ErrorKind::Unsupported.into())
}
