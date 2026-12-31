use crate::PortablePaths;
mod cpu;
mod devices;
mod ram;
use diag_model::{
    BenchMetric, CrossCorrelationSummary, DiagnosticTag, DriveStorageReport, EventsReport,
    GpuAndDisplayReport, PcieLinkInfo, PlatformReport, SessionReport, SnapshotDiff, SystemSnapshot,
    UnifiedTimelineReport, ValorantReadinessReport,
};
use std::{
    fmt::Display,
    io::{self, Write},
    path::Path,
};

pub fn diff_snapshots(old: &SystemSnapshot, new: &SystemSnapshot) -> SnapshotDiff {
    SnapshotDiff::between(old, new)
}

pub fn export_snapshot_json(snapshot: &SystemSnapshot, path: &Path) -> io::Result<()> {
    PortablePaths::current()?.save(path, |out| {
        serde_json::to_writer_pretty(&mut *out, snapshot)?;
        writeln!(out)
    })
}

pub fn export_snapshot_markdown(snapshot: &SystemSnapshot, path: &Path) -> io::Result<()> {
    PortablePaths::current()?.save(path, |out| write_snapshot_markdown(out, snapshot))
}

pub(crate) fn cell(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            c if c.is_control() => text.push(' '),
            '&' => text.push_str("&amp;"),
            '<' => text.push_str("&lt;"),
            '>' => text.push_str("&gt;"),
            '\\' | '|' | '*' | '_' | '[' | ']' | '~' | '\x60' => {
                text.push('\\');
                text.push(c);
            }
            _ => text.push(c),
        }
    }
    text
}

pub(crate) fn table<const N: usize>(
    out: &mut dyn Write,
    title: &str,
    columns: [&str; N],
    rows: impl IntoIterator<Item = [String; N]>,
) -> io::Result<()> {
    let mut rows = rows.into_iter().peekable();
    if rows.peek().is_none() {
        return Ok(());
    }
    writeln!(out, "\n## {title}\n")?;
    writeln!(out, "| {} |", columns.join(" | "))?;
    writeln!(out, "|{}|", ["---"; N].join("|"))?;
    for row in rows {
        writeln!(out, "| {} |", row.map(|s| cell(&s)).join(" | "))?;
    }
    Ok(())
}

pub(crate) fn value<T: Display>(item: Option<T>) -> String {
    item.map_or_else(|| "—".into(), |v| v.to_string())
}

fn tags(items: &[DiagnosticTag]) -> String {
    items
        .iter()
        .map(|t| format!("{t:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn link(pcie: Option<&PcieLinkInfo>) -> String {
    pcie.map_or_else(
        || "—".into(),
        |p| {
            format!(
                "Gen{} ×{} / Gen{} ×{}",
                value(p.current_gen),
                value(p.current_width),
                value(p.max_gen),
                value(p.max_width)
            )
        },
    )
}

fn events(out: &mut dyn Write, report: &EventsReport) -> io::Result<()> {
    table(
        out,
        "Events",
        ["Category", "Count"],
        report
            .summary
            .by_category
            .iter()
            .map(|(k, n)| [format!("{k:?}"), n.to_string()])
            .chain(std::iter::once([
                "NormalShutdown".into(),
                report.summary.normal_shutdown_count.to_string(),
            ])),
    )?;
    table(
        out,
        "Incidents",
        ["UTC", "Severity", "Code", "Device / file", "Tags"],
        report.incidents.iter().map(|i| {
            [
                i.timestamp_utc.to_rfc3339(),
                format!("{:?}", i.severity),
                i.primary_code.clone(),
                value(i.device_or_file.as_deref()),
                tags(&i.tags),
            ]
        }),
    )
}

fn timeline(out: &mut dyn Write, report: &UnifiedTimelineReport) -> io::Result<()> {
    // Retain a bounded, chronological tail. Full field maps stay in JSON.
    const LIMIT: usize = 100;
    let total = report.entries.len();
    let rows = &report.entries[total.saturating_sub(LIMIT)..];
    table(
        out,
        "Timeline",
        ["Lookback days", "Clusters", "Entries", "Latest shown"],
        [[
            report.lookback_days.to_string(),
            report.clusters.len().to_string(),
            total.to_string(),
            rows.len().to_string(),
        ]],
    )?;
    table(
        out,
        "Timeline entries",
        ["UTC", "Kind", "Lane", "Source", "Summary"],
        rows.iter().map(|e| {
            [
                e.timestamp_utc.to_rfc3339(),
                format!("{:?}", e.kind),
                format!("{:?}", e.lane),
                e.source.clone(),
                e.summary.clone(),
            ]
        }),
    )?;
    table(
        out,
        "Timeline channels",
        ["Warning"],
        report.channel_warnings.iter().map(|w| [w.clone()]),
    )
}

fn readiness(out: &mut dyn Write, report: &ValorantReadinessReport) -> io::Result<()> {
    let services = &report.vanguard_services;
    table(
        out,
        "Valorant Readiness",
        [
            "Platform preflight",
            "Blockers",
            "Warnings",
            "vgk status / start",
            "vgc status / start",
        ],
        [[
            format!("{:?}", report.overall),
            report.blocker_count.to_string(),
            report.warning_count.to_string(),
            format!("{} / {}", services.vgk_status, services.vgk_start_type),
            format!("{} / {}", services.vgc_status, services.vgc_start_type),
        ]],
    )?;
    table(
        out,
        "VALORANT launch observations",
        ["Observation", "Value"],
        std::iter::once(["Launch evidence".into(), report.launch_summary(true).into()]).chain(
            report
                .runtime
                .iter()
                .flat_map(|r| r.rows(true))
                .map(|(label, value)| [label.to_owned(), value]),
        ),
    )?;
    table(
        out,
        "Vanguard checks",
        ["Item", "Observed", "Status", "Reference code", "Check"],
        report.checks.iter().map(|item| {
            [
                item.label.clone(),
                item.observed_value.clone(),
                format!("{:?}", item.status).to_ascii_uppercase(),
                value(item.related_code.as_deref()),
                value(item.check_location.as_deref()),
            ]
        }),
    )?;
    if let Some(h) = &report.hvci {
        table(
            out,
            "HVCI evidence",
            ["Source", "Measurement"],
            h.rows(true)
                .into_iter()
                .map(|(label, value)| [label.to_owned(), value]),
        )?;
    }
    Ok(())
}

fn storage(out: &mut dyn Write, drives: &[DriveStorageReport]) -> io::Result<()> {
    table(
        out,
        "Storage",
        [
            "Disk",
            "Model",
            "Serial",
            "Media",
            "Firmware",
            "Bytes",
            "PCIe current / max",
            "Tags",
        ],
        drives.iter().map(|d| {
            [
                d.device_index.to_string(),
                d.model.clone(),
                d.serial.clone(),
                format!("{:?}", d.media_kind),
                d.firmware.clone(),
                d.capacity_bytes.to_string(),
                link(d.pcie_link.as_ref()),
                tags(&d.tags),
            ]
        }),
    )?;
    table(
        out,
        "SSD score breakdown",
        [
            "Disk",
            "Overall",
            "SMART baseline",
            "Scan deduction",
            "Event deduction",
            "Event limit applied",
            "Breakdown",
            "Assessment",
        ],
        drives
            .iter()
            .filter(|d| !d.health_grade_note.is_empty())
            .map(|d| {
                let losses = d
                    .score_breakdown
                    .iter()
                    .filter(|item| item.category != "SMART" || item.delta != 0)
                    .map(|item| format!("{} {} {:+}", item.category, item.reason, item.delta))
                    .collect::<Vec<_>>()
                    .join(" · ");
                [
                    d.device_index.to_string(),
                    value(d.ssd_health.as_ref().map(|s| s.health)),
                    value(d.smart_score_available.then_some(d.smart_health_score)),
                    value(
                        d.smart_score_available
                            .then_some(-i16::from(d.scan_health_penalty)),
                    ),
                    value(
                        d.linked_event_counts
                            .as_ref()
                            .map(|_| -i16::from(d.event_stability_penalty)),
                    ),
                    d.event_penalty_capped.to_string(),
                    losses,
                    d.health_grade_note.clone(),
                ]
            }),
    )?;
    table(
        out,
        "NVMe SMART",
        [
            "Disk",
            "°C",
            "Critical",
            "Spare %",
            "Used %",
            "Hours",
            "Unsafe shutdowns",
            "Media errors",
            "Error log",
        ],
        drives.iter().filter_map(|d| {
            d.nvme_smart.as_ref().map(|s| {
                [
                    d.device_index.to_string(),
                    value(s.temperature_c),
                    format!("0x{:02X}", s.critical_warning),
                    value(s.available_spare_pct),
                    value(s.percentage_used),
                    value(s.power_on_hours),
                    value(s.unsafe_shutdowns),
                    s.media_errors.to_string(),
                    s.error_info_log_entries.to_string(),
                ]
            })
        }),
    )?;
    table(
        out,
        "ATA SMART",
        [
            "Disk",
            "°C",
            "Hours",
            "Reallocated",
            "Pending",
            "Uncorrectable",
            "CRC",
            "Spin retries",
        ],
        drives.iter().filter_map(|d| {
            d.ata_smart.as_ref().map(|s| {
                [
                    d.device_index.to_string(),
                    value(s.temperature_c),
                    value(s.power_on_hours),
                    value(s.reallocated_sectors),
                    value(s.pending_sectors),
                    value(s.uncorrectable_sectors),
                    value(s.udma_crc_errors),
                    value(s.spin_retry_count),
                ]
            })
        }),
    )?;
    benchmarks(out, drives)?;
    table(
        out,
        "Surface scan",
        [
            "Disk",
            "Mode",
            "Status",
            "Bytes scanned",
            "Read failures",
            "Damaged",
            "Slow",
            "Peak °C",
        ],
        drives.iter().filter_map(|d| {
            d.scan.as_ref().map(|s| {
                [
                    d.device_index.to_string(),
                    format!("{:?}", s.mode),
                    format!("{:?}", s.status),
                    s.bytes_scanned.to_string(),
                    s.read_failures.to_string(),
                    s.damaged_cells.to_string(),
                    s.slow_cells.to_string(),
                    value(s.peak_temp_c),
                ]
            })
        }),
    )
}

fn benchmarks(out: &mut dyn Write, drives: &[DriveStorageReport]) -> io::Result<()> {
    let reports = drives.iter().filter_map(|d| d.last_benchmark.as_ref());
    table(
        out,
        "Drive benchmarks",
        [
            "Disk",
            "UTC",
            "Mode",
            "Volume",
            "Preset",
            "MiB",
            "Passes",
            "Pattern",
            "Start / peak °C",
            "Thermal pauses",
            "PCIe current / max",
        ],
        reports.clone().map(|b| {
            let c = &b.config;
            [
                c.drive_index.to_string(),
                b.completed_at_utc.to_rfc3339(),
                format!("{:?}", c.mode),
                value(c.volume_root.as_deref()),
                format!("{:?}", c.preset),
                c.test_size_mib.to_string(),
                c.passes.to_string(),
                if c.mode == diag_model::BenchMode::ReadOnlyRaw {
                    "—".into()
                } else {
                    format!("{:?}", c.data_pattern)
                },
                format!("{} / {}", value(b.start_temp_c), value(b.peak_temp_c)),
                b.thermal_paused_count.to_string(),
                link(b.pcie_link.as_ref()),
            ]
        }),
    )?;
    fn metric(m: Option<&BenchMetric>, f: fn(&BenchMetric) -> f64) -> String {
        value(
            m.map(f)
                .filter(|v| v.is_finite())
                .map(|v| format!("{v:.2}")),
        )
    }
    table(
        out,
        "Benchmark results",
        [
            "Disk",
            "Profile",
            "Threads",
            "Read MB/s",
            "Write MB/s",
            "Read IOPS",
            "Write IOPS",
            "Read avg µs",
            "Read P99 µs",
            "Write avg µs",
            "Write P99 µs",
        ],
        reports.flat_map(|b| {
            b.profiles.iter().map(move |p| {
                let (r, w) = (p.read.as_ref(), p.write.as_ref());
                [
                    b.config.drive_index.to_string(),
                    p.profile.label().into(),
                    p.actual_threads.to_string(),
                    metric(r, |m| m.mb_per_sec),
                    metric(w, |m| m.mb_per_sec),
                    metric(r, |m| m.iops),
                    metric(w, |m| m.iops),
                    metric(r, |m| m.latency_avg_us),
                    metric(r, |m| m.latency_p99_us),
                    metric(w, |m| m.latency_avg_us),
                    metric(w, |m| m.latency_p99_us),
                ]
            })
        }),
    )
}

#[test]
fn markdown_has_read_latency_and_leaves_unmeasured_writes_empty() {
    use diag_model::{BenchProfileKind, BenchProfileResult, DriveBenchmarkReport};
    let mut snapshot = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 7, None);
    snapshot.storage = Some(vec![DriveStorageReport {
        last_benchmark: Some(DriveBenchmarkReport {
            profiles: vec![BenchProfileResult {
                profile: BenchProfileKind::Rnd4KQ1T1,
                actual_threads: 1,
                read: Some(BenchMetric {
                    mb_per_sec: 66.1,
                    iops: 16137.,
                    latency_avg_us: 60.5,
                    latency_p99_us: 80.2,
                    ..Default::default()
                }),
                write: None,
            }],
            ..Default::default()
        }),
        ..Default::default()
    }]);
    let mut bytes = Vec::new();
    write_snapshot_markdown(&mut bytes, &snapshot).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("Read avg µs | Read P99 µs"));
    assert!(text.contains("RND4K Q1T1 | 1 | 66.10 | — | 16137.00 | — | 60.50 | 80.20 | — | —"));
}

fn graphics(out: &mut dyn Write, report: &GpuAndDisplayReport) -> io::Result<()> {
    table(
        out,
        "GPU",
        [
            "Adapter",
            "Name",
            "VEN:DEV",
            "Driver",
            "WDDM",
            "PCIe current / max",
            "VRAM bytes",
            "Core °C",
            "Hotspot °C",
            "Tags",
        ],
        report.adapters.iter().map(|g| {
            [
                g.adapter_index.to_string(),
                g.name.clone(),
                format!("{:04X}:{:04X}", g.vendor_id, g.device_id),
                value(g.driver_version.as_deref()),
                value(g.wddm_version.as_deref()),
                link(g.pcie_link.as_ref()),
                g.vram_dedicated_bytes.to_string(),
                value(g.telemetry.as_ref().and_then(|t| t.core_temp_c)),
                value(g.telemetry.as_ref().and_then(|t| t.hotspot_temp_c)),
                tags(&g.tags),
            ]
        }),
    )?;
    table(
        out,
        "Display",
        [
            "Display",
            "Monitor",
            "GPU",
            "Mode",
            "Hz",
            "Max Hz",
            "HDR enabled",
            "VRR supported",
            "Tags",
        ],
        report.displays.iter().map(|d| {
            [
                d.display_name.clone(),
                value(d.monitor_name.as_deref()),
                d.adapter_name.clone(),
                format!("{} × {}", d.width, d.height),
                format!("{:.3}", d.current_refresh_hz),
                value(d.max_refresh_hz_at_current_res),
                value(d.hdr_enabled),
                value(d.vrr_supported),
                tags(&d.tags),
            ]
        }),
    )
}

fn platform(out: &mut dyn Write, report: &PlatformReport) -> io::Result<()> {
    let flags = &report.flags;
    let memory = &report.memory;
    table(
        out,
        "Platform",
        [
            "Board",
            "BIOS",
            "BIOS date",
            "RAM bytes",
            "DIMMs",
            "ReBAR",
            "VBS",
            "HVCI",
            "Power plan",
            "USB churn",
            "Tags",
        ],
        [[
            value(report.baseboard.as_ref().map(|b| &b.product)),
            value(report.bios.as_ref().map(|b| &b.version)),
            value(report.bios.as_ref().map(|b| &b.release_date)),
            memory.total_capacity_bytes.to_string(),
            format!("{}/{}", memory.populated_slots, memory.total_slots),
            value(flags.resizable_bar),
            flags.vbs_status.clone(),
            value(flags.hvci_memory_integrity),
            value(flags.active_power_plan_name.as_deref()),
            value(
                report
                    .usb_pnp_churn
                    .log_accessible
                    .then_some(report.usb_pnp_churn.disconnect_reconnect_events),
            ),
            tags(&report.tags),
        ]],
    )?;
    table(
        out,
        "Memory",
        [
            "Slot",
            "Type",
            "Bytes",
            "Part",
            "Rated MT/s",
            "Configured MT/s",
        ],
        memory.dimms.iter().filter(|d| d.populated).map(|d| {
            [
                d.slot_locator.clone(),
                d.memory_type.clone(),
                d.capacity_bytes.to_string(),
                value(d.part_number.as_deref()),
                value(d.rated_speed_mts),
                value(d.configured_speed_mts),
            ]
        }),
    )?;
    table(
        out,
        "PnP",
        ["Device", "Class", "Instance", "Code", "Name"],
        report.device_problems.iter().map(|p| {
            [
                p.friendly_name.clone(),
                p.class_name.clone(),
                p.instance_id.clone(),
                p.problem_code.to_string(),
                p.problem_name.clone(),
            ]
        }),
    )
}

fn bindings(out: &mut dyn Write, report: &CrossCorrelationSummary) -> io::Result<()> {
    table(
        out,
        "Drive events",
        [
            "Disk",
            "Model",
            "stornvme 129",
            "disk 153",
            "disk 7/11/51",
            "NTFS 55/137",
            "WHEA 17",
            "Unsafe shutdowns",
            "KP41 (system)",
            "KP41 (same incident)",
            "Latest UTC",
        ],
        report.drives.iter().map(|d| {
            [
                d.device_index.to_string(),
                d.model.clone(),
                d.stornvme_129.to_string(),
                d.disk_153.to_string(),
                d.disk_7_11_51.to_string(),
                d.ntfs_55_137.to_string(),
                d.whea_17.to_string(),
                value(d.smart_unsafe_shutdowns),
                d.system_kp41_count.to_string(),
                d.correlated_kp41.to_string(),
                value(d.latest_event_utc.map(|time| time.to_rfc3339())),
            ]
        }),
    )?;
    table(
        out,
        "GPU events",
        [
            "Adapter",
            "Name",
            "LKE 141/117/193",
            "Display 4101",
            "Driver errors",
            "WHEA 17",
        ],
        report.gpus.iter().map(|g| {
            [
                g.adapter_index.to_string(),
                g.name.clone(),
                g.tdr_141_117_193.to_string(),
                g.display_4101.to_string(),
                g.driver_errors.to_string(),
                g.whea_17_matched.to_string(),
            ]
        }),
    )
}

fn session(out: &mut dyn Write, report: &SessionReport) -> io::Result<()> {
    let s = &report.summary;
    table(
        out,
        "Session",
        [
            "Start UTC",
            "End UTC",
            "ETW Present",
            "ETW DPC",
            "Samples",
            "FPS",
            "1% low",
            "Max frame ms",
            "Spikes",
        ],
        [[
            report.started_at_utc.to_rfc3339(),
            report.ended_at_utc.to_rfc3339(),
            report.etw_present_active.to_string(),
            report.etw_dpc_active.to_string(),
            s.sample_count.to_string(),
            value(s.fps_avg),
            value(s.fps_1_percent_low),
            value(s.max_frame_time_ms),
            s.spike_count.to_string(),
        ]],
    )?;
    table(
        out,
        "Session tags",
        ["Tag", "Count"],
        s.tag_counts
            .iter()
            .map(|(tag, n)| [format!("{tag:?}"), n.to_string()]),
    )?;
    table(
        out,
        "Spikes",
        ["Offset ms", "UTC", "Tags", "Metrics"],
        report.spikes.iter().map(|spike| {
            [
                spike.offset_ms.to_string(),
                spike.timestamp_utc.to_rfc3339(),
                tags(&spike.tags),
                spike
                    .trigger_metrics
                    .iter()
                    .map(|(key, v)| format!("{key}={v}"))
                    .collect::<Vec<_>>()
                    .join(", "),
            ]
        }),
    )?;
    table(
        out,
        "Session sources",
        ["Degraded"],
        report.degraded_reasons.iter().map(|r| [r.clone()]),
    )
}

fn kernel_sensors(out: &mut dyn Write, s: &diag_model::KernelSensorSnapshot) -> io::Result<()> {
    table(
        out,
        "Kernel sensors",
        ["Sample UTC", "PawnIO", "CPU", "Super I/O"],
        [[
            s.sampled_at_utc.to_rfc3339(),
            format!("{:?}", s.status),
            s.cpu_vendor.clone(),
            value(s.superio_chip.as_deref()),
        ]],
    )?;
    if !s.status.is_active() {
        return Ok(());
    }
    let cpu = [
        ("Package", s.cpu_package_temp_c, "°C"),
        ("Max core", s.cpu_max_core_temp_c, "°C"),
        ("Package power", s.cpu_package_power_w, "W"),
        ("Vcore", s.cpu_vcore_v, "V"),
    ]
    .into_iter()
    .map(|(label, v, unit)| ["CPU".into(), label.into(), value(v), unit.into()]);
    let temps = [
        ("Core", &s.cpu_core_temps),
        ("Board", &s.board_temps),
        ("DIMM", &s.dimm_temps),
    ]
    .into_iter()
    .flat_map(|(source, group)| {
        group.iter().map(move |v| {
            [
                source.into(),
                v.label.clone(),
                v.celsius.to_string(),
                "°C".into(),
            ]
        })
    });
    let fans = s.fans.iter().map(|v| {
        [
            "Fan".into(),
            v.label.clone(),
            v.rpm.to_string(),
            "RPM".into(),
        ]
    });
    let volts = s.voltages.iter().map(|v| {
        [
            "Voltage".into(),
            v.label.clone(),
            v.volts.to_string(),
            "V".into(),
        ]
    });
    table(
        out,
        "Temperatures, power and cooling",
        ["Source", "Sensor", "Value", "Unit"],
        cpu.chain(temps).chain(fans).chain(volts),
    )
}

#[test]
fn sensor_markdown_escapes_labels_and_omits_inactive_measurements() {
    use diag_model::{FanReading, KernelSensorSnapshot, PawnioStatus, TempReading};
    let mut data = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 7, None);
    let render = |s: &SystemSnapshot| {
        let mut bytes = Vec::new();
        write_snapshot_markdown(&mut bytes, s).unwrap();
        String::from_utf8(bytes).unwrap()
    };
    assert!(!render(&data).contains("Kernel sensors"));
    data.kernel_sensors = Some(KernelSensorSnapshot {
        status: PawnioStatus::ActiveManaged,
        cpu_package_temp_c: Some(49.5),
        board_temps: vec![TempReading {
            label: "VRM MOS".into(),
            celsius: 61.,
        }],
        fans: vec![FanReading {
            label: "CPU_FAN|a\nb".into(),
            rpm: 1250,
        }],
        ..Default::default()
    });
    let text = render(&data);
    assert!(text.contains("| CPU | Package | 49.5 | °C |"));
    assert!(text.contains("| CPU | Package power | — | W |"));
    assert!(text.contains("| Board | VRM MOS | 61 | °C |"));
    assert!(text.contains(r"| Fan | CPU\_FAN\|a b | 1250 | RPM |"));
    data.kernel_sensors.as_mut().unwrap().status = PawnioStatus::Disabled;
    assert!(!render(&data).contains("1250"));
}

fn sensor_tree(
    out: &mut dyn Write,
    report: &diag_model::UnifiedSensorTreeReport,
) -> io::Result<()> {
    table(
        out,
        "Sensors",
        ["Sample UTC", "PawnIO"],
        [[
            report.sampled_at_utc.to_rfc3339(),
            crate::sensor_format::state(&report.pawnio_status),
        ]],
    )?;
    for node in &report.nodes {
        let name = cell(&node.name);
        let label = format!("{:?} · {name}", node.kind);
        let rows = node.groups.iter().flat_map(|g| {
            g.rows.iter().map(move |r| {
                let blocked = r.source_tier == diag_model::SensorSourceTier::PawnIo
                    && !report.pawnio_status.is_active();
                let fmt = |v| r.format_value(if blocked { None } else { v });
                [
                    format!("{} / {}", g.category.label(), r.label),
                    crate::sensor_format::current_text(r, &report.pawnio_status),
                    fmt(r.min),
                    fmt(r.max),
                ]
            })
        });
        table(out, &label, ["Sensor", "Value", "Min", "Max"], rows)?;
    }
    Ok(())
}

pub fn write_snapshot_markdown(out: &mut dyn Write, snapshot: &SystemSnapshot) -> io::Result<()> {
    writeln!(out, "# pc-diag")?;
    table(
        out,
        "Snapshot",
        ["UTC", "Schema", "Lookback days"],
        [[
            snapshot.captured_at_utc.to_rfc3339(),
            snapshot.schema_version.to_string(),
            snapshot.lookback_days.to_string(),
        ]],
    )?;
    if let Some(report) = &snapshot.events {
        events(out, report)?;
    }
    if let Some(report) = &snapshot.timeline {
        timeline(out, report)?;
    }
    if let Some(drives) = &snapshot.storage {
        storage(out, drives)?;
    }
    if let Some(report) = &snapshot.gpu {
        graphics(out, report)?;
    }
    if let Some(report) = &snapshot.platform {
        platform(out, report)?;
        if let Some(r) = &report.valorant_readiness {
            readiness(out, r)?;
        }
    }
    if let Some(report) = &snapshot.kernel_sensors {
        kernel_sensors(out, report)?;
    }
    if let Some(tree) = &snapshot.sensor_tree {
        sensor_tree(out, tree)?;
    }
    if let Some(report) = &snapshot.last_cpu_degradation {
        cpu::write(out, report)?;
    }
    if let Some(report) = &snapshot.ram_test_report {
        ram::native(out, report)?;
    }
    if let Some(report) = &snapshot.imported_memtest86 {
        ram::external(out, report)?;
    }
    if let Some(report) = &snapshot.devices_drivers {
        devices::write(out, report)?;
    }
    if let Some(report) = &snapshot.correlations {
        bindings(out, report)?;
    }
    if let Some(report) = &snapshot.session {
        session(out, report)?;
    }
    table(
        out,
        "Warnings",
        ["Source"],
        snapshot.warnings.iter().map(|w| [w.clone()]),
    )
}
