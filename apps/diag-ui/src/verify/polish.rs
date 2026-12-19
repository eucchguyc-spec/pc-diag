//! Renderer-only full-page states. No diagnostics, event queries or native actions.
use super::{cpu, sensors};
use crate::state::State;
use diag_model::*;
use std::{
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

pub(super) fn fixture(s: &mut State, index: usize) {
    s.job = None;
    s.status.clear();
    s.snapshot_generation += 1;
    s.local_time = index != 2;
    if index == 5 {
        cpu::fixture(s, 1, false);
    } else {
        s.cpu = Default::default();
    }
    sensors::fixture(s, if index == 0 { 0 } else { 3 });
    let time = |dt: u64| UNIX_EPOCH + Duration::from_millis(1_741_061_563_643 + dt);
    let snap = Arc::make_mut(s.snapshot.as_mut().unwrap());
    snap.captured_at_utc = time(800_000).into();
    let mut pnp = DevicesDriversReport {
        collected_at_utc: snap.captured_at_utc,
        ..Default::default()
    };
    for n in 0..203 {
        pnp.devices.push(DeviceEntry {
            instance_id: format!(r"ROOT\DEMO\{n}"),
            status: DeviceHealthStatus::Healthy,
            subsystem: if n < 25 {
                DeviceSubsystem::Usb
            } else {
                DeviceSubsystem::Other
            },
            ..Default::default()
        });
    }
    pnp.summarize();
    snap.devices_drivers = Some(pnp);
    let mut report = UnifiedTimelineReport {
        lookback_days: 14,
        ..Default::default()
    };
    let mut related = vec![];
    for (ms, provider, num, record, summary) in [
        (
            0,
            "Microsoft-Windows-Kernel-Power",
            41,
            7247,
            "Unexpected restart",
        ),
        (
            3,
            "Microsoft-Windows-Kernel-PnP",
            219,
            7250,
            "Virtual display · Driver initialization",
        ),
        (
            6887,
            "EventLog",
            6008,
            7213,
            "Previous shutdown was unexpected",
        ),
    ] {
        let r = RawEventRecord {
            timestamp_utc: time(ms).into(),
            provider: provider.into(),
            event_id: num,
            event_record_id: Some(record),
            channel: Some("System".into()),
            level: if num == 219 { 3 } else { 2 },
            fields: if num == 41 {
                [
                    ("BugcheckCode".into(), "0".into()),
                    ("PowerButtonTimestamp".into(), "0".into()),
                ]
                .into()
            } else {
                Default::default()
            },
            raw_xml: None,
        };
        let label = provider.trim_start_matches("Microsoft-Windows-");
        report.entries.push(TimelineEntry {
            id: format!("example.{record}"),
            channel: r.channel.clone(),
            event_record_id: r.event_record_id,
            timestamp_utc: r.timestamp_utc,
            lane: if num == 219 {
                TimelineLane::DriverService
            } else {
                TimelineLane::BootPower
            },
            kind: if num == 219 {
                TimelineKind::Warning
            } else {
                TimelineKind::Error
            },
            severity: if num == 219 {
                Severity::Warn
            } else {
                Severity::Fail
            },
            source: format!("{label} {num}"),
            incident_id: (num != 219).then(|| "example".into()),
            code: if num == 41 { Some("KP41".into()) } else { None },
            details: r.fields.clone(),
            summary: summary.into(),
        });
        if num != 219 {
            related.push(r);
        }
    }
    report.clusters.push(TimelineCluster {
        start_utc: time(0).into(),
        end_utc: time(6887).into(),
        entry_count: 3,
        error_count: 2,
        ..Default::default()
    });
    for e in &report.entries {
        *report.lane_counts.entry(e.lane).or_default() += 1;
    }
    snap.timeline = Some(report);
    let events = snap.events.as_mut().unwrap();
    events
        .summary
        .by_category
        .insert(IncidentCategory::SuddenPowerLoss, 1);
    events.incidents.push(Incident {
        id: "example".into(),
        category: IncidentCategory::SuddenPowerLoss,
        timestamp_utc: time(0).into(),
        primary_code: "KP41".into(),
        severity: Severity::Fail,
        tags: vec![DiagnosticTag::SuddenPowerLoss],
        related_events: related,
        device_or_file: None,
        bugcheck_name: None,
        related_dumps: Vec::new(),
        related_wer: Vec::new(),
    });
    snap.storage = Some(
        [("Example NVMe 4 TB", 97), ("Example SATA SSD", 93)]
            .into_iter()
            .enumerate()
            .map(|(i, (model, health))| DriveStorageReport {
                device_index: i as u32,
                model: model.into(),
                media_kind: if i == 0 {
                    DriveMediaKind::Nvme
                } else {
                    DriveMediaKind::SataSsd
                },
                ssd_health: Some(P3LHealthResult {
                    health,
                    grade: HealthGrade::Good,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .collect(),
    );
    let cpu = diag_core::CpuMemorySample {
        name: if index == 5 {
            "Example CPU · 8P + 16E"
        } else {
            "Example CPU · 8P + 4E"
        }
        .into(),
        cores: (0..if index == 5 { 24 } else { 12 })
            .map(|index| diag_core::CoreSample {
                index,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    snap.sensor_tree = Some(diag_core::SensorTreeCollector::default().collect(
        diag_core::SensorInputs {
            cpu: &cpu,
            board: "Example board",
            dimms: 2,
            memory_name: "DDR4",
            gpus: &[],
            disks: &[],
            status: PawnioStatus::Disabled,
            kernel: None,
        },
    ));
    if index == 4 {
        let mut old = snap.clone();
        old.events = None;
        let data = old.devices_drivers.as_mut().unwrap();
        data.devices[0].driver_version = Some("1.0".into());
        snap.devices_drivers.as_mut().unwrap().devices[0].driver_version = Some("2.0".into());
        old.storage.as_mut().unwrap()[0]
            .ssd_health
            .as_mut()
            .unwrap()
            .health = 98;
        s.diff = Some(SnapshotDiff::between(&old, snap));
        s.inputs = [
            Some("snapshot-A.json".into()),
            Some("snapshot-B.json".into()),
        ];
    }
    if index == 5
        && let Some(p) = &s.cpu.progress
    {
        s.status = crate::cpu_diag::summary(s.lang, p);
    }
    if index == 6 {
        s.navigation.open();
    }
}
