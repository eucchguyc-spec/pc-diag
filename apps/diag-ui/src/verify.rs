//! Opt-in debug-only visual smoke run. Save renderer frames, never the desktop.
use crate::state::{Action, Lang, Page, State};
mod cpu;
mod devices;
mod picker;
mod polish;
pub(crate) mod ram;
mod sensors;
mod storage;
mod tree;
use eframe::egui::{self, ViewportCommand};
use std::{io::Write, time::Duration};

#[derive(Default)]
pub(crate) struct Screens {
    enabled: bool,
    frame: u32,
    popup_start: Option<std::time::Instant>,
    index: usize,
    waiting: bool,
    writes: Vec<std::thread::JoinHandle<()>>,
    small: bool,
    hvci: bool,
    picker: bool,
    picker_cycles: bool,
    storage: bool,
    sensors: bool,
    tree: bool,
    recorded: bool,
    cpu: bool,
    cpu_recorded: bool,
    devices: bool,
    devices_recorded: bool,
    polish: bool,
    update: bool,
    ram: bool,
}
impl Screens {
    pub(crate) fn synthetic(&self) -> bool {
        self.update
            || self.ram
            || self.polish
            || self.picker
            || self.storage
            || self.sensors
            || self.tree
            || self.recorded
            || self.cpu
            || self.cpu_recorded
            || self.devices
            || self.devices_recorded
    }
    pub(crate) fn new() -> Self {
        let enabled = std::env::args_os().any(|a| a == "--verify-ui");
        Self {
            enabled,
            update: enabled && std::env::args_os().any(|a| a == "--verify-update"),
            ram: enabled && std::env::args_os().any(|a| a == "--verify-ram"),
            polish: enabled && std::env::args_os().any(|a| a == "--verify-polish"),
            devices: enabled && std::env::args_os().any(|a| a == "--verify-devices"),
            devices_recorded: enabled
                && std::env::args_os().any(|a| a == "--verify-devices-recorded"),
            cpu: enabled && std::env::args_os().any(|a| a == "--verify-cpu"),
            cpu_recorded: enabled && std::env::args_os().any(|a| a == "--verify-cpu-recorded"),
            storage: enabled && std::env::args_os().any(|a| a == "--verify-storage"),
            sensors: enabled && std::env::args_os().any(|a| a == "--verify-sensors"),
            tree: enabled && std::env::args_os().any(|a| a == "--verify-tree"),
            recorded: enabled && std::env::args_os().any(|a| a == "--verify-tree-recorded"),
            picker: enabled
                && std::env::args_os()
                    .any(|a| a == "--verify-picker" || a == "--verify-picker-cycles"),
            picker_cycles: enabled && std::env::args_os().any(|a| a == "--verify-picker-cycles"),
            hvci: std::env::args_os().any(|a| a == "--verify-hvci"),
            small: std::env::args_os().any(|a| a == "--verify-small"),
            ..Default::default()
        }
    }
    pub(crate) fn step(
        &mut self,
        ctx: &egui::Context,
        state: &mut State,
        timeline: &mut crate::timeline::Timeline,
        charts: &mut crate::charts::Charts,
    ) {
        if !self.enabled {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(60));
        if self.picker_cycles {
            if picker::cycle(ctx, state, self.frame) {
                self.enabled = false;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            self.frame += 1;
            return;
        }
        if !self.synthetic()
            && (state.busy() || (state.snapshot.is_none() && state.error.is_none()))
        {
            return;
        }
        let pages = [
            Page::Overview,
            Page::Events,
            Page::Gpu,
            Page::Platform,
            Page::Storage,
            Page::Session,
            Page::Diff,
            Page::Overview,
            Page::Timeline,
            Page::Timeline,
            Page::Overview,
        ];
        let pages = if self.ram {
            &[Page::Ram; 5][..]
        } else if self.update {
            &[Page::Overview; 10][..]
        } else if self.polish {
            &[
                Page::Overview,
                Page::Timeline,
                Page::Timeline,
                Page::Events,
                Page::Diff,
                Page::Overview,
                Page::Overview,
            ][..]
        } else if self.devices_recorded {
            &[Page::Devices; 2][..]
        } else if self.devices {
            &[Page::Devices; 4][..]
        } else if self.cpu_recorded {
            &[Page::CpuDiag][..]
        } else if self.cpu {
            &[Page::CpuDiag; 3][..]
        } else if self.recorded {
            &[Page::Sensors; 2][..]
        } else if self.tree {
            &[Page::Sensors; 4][..]
        } else if self.sensors {
            &[
                Page::Platform,
                Page::Overview,
                Page::Platform,
                Page::Platform,
            ][..]
        } else if self.storage {
            &[Page::Storage; 4][..]
        } else if self.picker {
            &[Page::Session; 3][..]
        } else if self.hvci {
            &[Page::Platform, Page::Overview][..]
        } else {
            &pages[..]
        };
        if self.index >= pages.len() {
            if self.writes.iter().all(|t| t.is_finished()) {
                self.enabled = false;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            return;
        }
        if self.frame == 0 {
            state.page = pages[self.index];
            if self.hvci {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("show.hvci"), true));
            }
            state.lang = if self.small || (!self.update && self.index == 7) {
                Lang::En
            } else {
                Lang::Zh
            };
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(if self.small {
                egui::vec2(960., 580.)
            } else {
                egui::vec2(1320., 860.)
            }));
            if self.index == 8 {
                state.saved = None;
            }
            if self.index == 9
                && state.page == Page::Timeline
                && let Some(report) = state.snapshot.as_ref().and_then(|s| s.timeline.as_ref())
            {
                timeline.inspect_boot(report);
            }
            if self.index == 10 {
                crate::codes::open(
                    ctx,
                    "0x00000124",
                    Some(&crate::codes::Fields::from([("P1".into(), "0x4".into())])),
                );
            }
            if self.ram {
                ram::fixture(state, self.index);
            } else if self.update {
                polish::fixture(state, 0);
                crate::updates::fixture(state, self.index);
                self.popup_start = Some(std::time::Instant::now());
            } else if self.polish {
                polish::fixture(state, self.index);
                if self.index == 0 || self.index == 6 {
                    self.popup_start = Some(std::time::Instant::now());
                }
            } else if self.devices || self.devices_recorded {
                devices::fixture(state, self.index, self.devices_recorded);
                if self.index == 0 {
                    self.popup_start = Some(std::time::Instant::now());
                }
            } else if self.cpu || self.cpu_recorded {
                cpu::fixture(state, self.index, self.cpu_recorded);
                if self.index == 0 {
                    self.popup_start = Some(std::time::Instant::now());
                }
            } else if self.tree || self.recorded {
                tree::fixture(state, self.index, self.recorded);
                if self.index == 0 {
                    self.popup_start = Some(std::time::Instant::now());
                }
            } else if self.sensors {
                sensors::fixture(state, self.index);
                if self.index == 0 {
                    self.popup_start = Some(std::time::Instant::now());
                }
            } else if self.storage {
                storage::fixture(state, charts, self.index);
                if self.index == 0 {
                    self.popup_start = Some(std::time::Instant::now());
                }
            } else if self.picker {
                // Synthetic captions only. Never enumerate, pick or record on this path.
                picker::fixture(ctx, state, self.index);
                if self.index == 0 {
                    self.popup_start = Some(std::time::Instant::now());
                }
            } else if state.page == Page::Session {
                state.session_config.duration_secs = 4;
                state.send(Action::StartSession);
            }
            if state.page == Page::Diff {
                state.send(Action::ListSnapshots);
            }
        }
        if self.update && self.index != 6 {
            state.rules.highlight = None;
        }
        if self.update && self.index == 6 {
            let panel = &mut state.rules;
            panel.status.db_version = 2026121802;
            panel.status.entry_count = 465;
            panel.status.last_checked_at_utc = "2026-12-18T14:45:00Z".parse().ok();
            panel.status.last_outcome = "auto_updated".into();
            panel.status.source = "disk".into();
            panel.highlight = Some(std::time::Instant::now());
        }
        if self.polish
            && matches!(self.index, 1 | 2)
            && self.frame == 2
            && let Some(r) = state.snapshot.as_ref().and_then(|s| s.timeline.as_ref())
        {
            timeline.inspect_boot(r);
        }
        if self.storage
            && self.frame == 2
            && self.index < 2
            && let Some(map) = state.surface.as_mut()
        {
            // Feed two successive scan updates so the screenshot exercises the ETA.
            let map = std::sync::Arc::make_mut(map);
            map.elapsed_ms += 1000;
            map.bytes_processed += 174 << 25;
            map.bytes_scanned = map.bytes_processed;
            for cell in &mut std::sync::Arc::make_mut(&mut map.cells)[90_000..90_174] {
                cell.grade = diag_model::CellGrade::Excellent;
                cell.max_read_ms = Some(0.43);
            }
            map.map_version += 1;
        }
        if state.page == Page::Diff && self.frame == 2 && state.files.len() >= 2 {
            state.inputs = [Some(state.files[1].clone()), Some(state.files[0].clone())];
            state.send(Action::Compare);
        }
        // Wait for the initial resize and menu fade on high-refresh displays.
        if self.frame == 4
            && let Some(start) = self.popup_start
        {
            if start.elapsed() < Duration::from_millis(260) {
                return;
            }
            self.popup_start = None;
        }
        self.frame += 1;
        if self.frame == 5 {
            self.waiting = true;
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
        }
        if self.waiting
            && let Some(image) = ctx.input(|i| {
                i.events.iter().find_map(|event| match event {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            })
        {
            let file = format!(
                "data/qa/{}-{:?}-{}.bmp",
                if self.ram {
                    53 + self.index
                } else if self.update {
                    47 + self.index
                } else if self.polish {
                    40 + self.index
                } else if self.devices_recorded {
                    38 + self.index
                } else if self.devices {
                    34 + self.index
                } else if self.cpu_recorded {
                    33
                } else if self.cpu {
                    30 + self.index
                } else if self.recorded {
                    28 + self.index
                } else if self.tree {
                    24 + self.index
                } else if self.sensors {
                    20 + self.index
                } else if self.storage {
                    16 + self.index
                } else if self.picker {
                    13 + self.index
                } else if self.hvci {
                    11 + self.index
                } else {
                    self.index
                },
                pages[self.index],
                if self.small { "small" } else { "desktop" }
            );
            self.writes.push(std::thread::spawn(move || {
                if let Ok(paths) = diag_core::PortablePaths::current() {
                    let result: std::io::Result<()> =
                        paths.save(file.as_ref(), |w| write_bmp(w, &image));
                    if let Err(e) = result {
                        eprintln!("{e}");
                    }
                }
            }));
            self.waiting = false;
            self.index += 1;
            self.frame = 0;
        }
    }
}
fn write_bmp(w: &mut dyn Write, image: &egui::ColorImage) -> std::io::Result<()> {
    let [x, y] = image.size;
    let mut head = [0u8; 54];
    head[..2].copy_from_slice(b"BM");
    for (p, n) in [
        (2, 54 + x * y * 4),
        (10, 54),
        (14, 40),
        (18, x),
        (22, y),
        (26, 0x00200001),
    ] {
        head[p..p + 4].copy_from_slice(&(n as u32).to_le_bytes());
    }
    w.write_all(&head)?;
    for row in image.pixels.chunks_exact(x).rev() {
        for px in row {
            w.write_all(&[px.b(), px.g(), px.r(), 255])?;
        }
    }
    Ok(())
}

// Isolated native renderer benchmark. It cannot start any diagnostic work.
pub fn map_benchmark() -> Box<dyn eframe::App> {
    let raw = std::env::args_os().any(|a| a == "--raw-grid");
    let mut charts = crate::charts::Charts::default();
    if raw {
        charts.set_raw_for_probe();
    }
    Box::new(Probe {
        state: State {
            page: Page::Storage,
            job: Some(crate::state::Job::Scan),
            lang: Lang::Zh,
            surface: Some(std::sync::Arc::new(storage::map(u32::MAX))),
            ..Default::default()
        },
        charts,
        timeline: Default::default(),
        previous: std::time::Instant::now(),
        intervals: Vec::new(),
    })
}

// A complete 30 day window with 120k events, all nine lanes, no hardware queries.
pub fn timeline_benchmark() -> Box<dyn eframe::App> {
    use diag_model::{
        SystemSnapshot, TimelineCluster, TimelineEntry, TimelineKind, TimelineLane,
        UnifiedTimelineReport,
    };
    let now = std::time::SystemTime::now();
    let mut snapshot = SystemSnapshot::new(now.into(), 30, None);
    let mut report = UnifiedTimelineReport {
        lookback_days: 30,
        ..Default::default()
    };
    for i in 0..120_000usize {
        let lane = TimelineLane::ALL[i % 9];
        *report.lane_counts.entry(lane).or_default() += 1;
        report.entries.push(TimelineEntry {
            id: i.to_string(),
            lane,
            timestamp_utc: (now - Duration::from_millis(21_600 * (119_999 - i) as u64)).into(),
            kind: if i % 19 == 0 {
                TimelineKind::Error
            } else if i % 7 == 0 {
                TimelineKind::Warning
            } else {
                TimelineKind::Activity
            },
            source: format!("QA {lane:?}"),
            summary: format!("Renderer fixture {i}"),
            ..Default::default()
        });
    }
    report.clusters.push(TimelineCluster {
        start_utc: report.entries[0].timestamp_utc,
        end_utc: snapshot.captured_at_utc,
        entry_count: report.entries.len(),
        error_count: report
            .entries
            .iter()
            .filter(|e| e.kind == TimelineKind::Error)
            .count(),
        ..Default::default()
    });
    snapshot.timeline = Some(report);
    Box::new(Probe {
        state: State {
            snapshot: Some(std::sync::Arc::new(snapshot)),
            page: Page::Timeline,
            days: 30,
            lang: Lang::En,
            ..Default::default()
        },
        charts: Default::default(),
        timeline: Default::default(),
        previous: std::time::Instant::now(),
        intervals: Vec::new(),
    })
}

struct Probe {
    timeline: crate::timeline::Timeline,
    state: State,
    charts: crate::charts::Charts,
    previous: std::time::Instant,
    intervals: Vec<f64>,
}
impl eframe::App for Probe {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = std::time::Instant::now();
        self.intervals
            .push(now.duration_since(self.previous).as_secs_f64());
        self.previous = now;
        let frame = self.intervals.len();
        if let Some(map) = self.state.surface.as_mut() {
            let map = std::sync::Arc::make_mut(map);
            let n = 90_000 + frame * 64;
            if frame.is_multiple_of(12) {
                map.map_version += 1;
                for cell in &mut std::sync::Arc::make_mut(&mut map.cells)[n - 12 * 64..n] {
                    cell.grade = diag_model::CellGrade::Excellent;
                    cell.max_read_ms = Some(0.41);
                }
            }
            // Move a row or more every frame in the 1:1 viewport.
            map.bytes_processed = (n as u64) << 25;
            map.bytes_scanned = map.bytes_processed;
            map.elapsed_ms += 10;
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("pc-diag   /   Renderer benchmark   /   Synthetic data only");
            if self.state.page == Page::Timeline {
                self.timeline.show(ui, &mut self.state);
            } else {
                self.charts.show(ui, &mut self.state);
            }
        });
        self.state.actions.clear();
        if frame > 330 {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if frame == 330 {
            let sample = &mut self.intervals[30..];
            sample.sort_by(f64::total_cmp);
            eprintln!(
                "Native egui | 120000 {} | 300 frames | mean {:.2} Hz | p50 {:.3} ms | p95 {:.3} ms | scale {:.2}",
                if self.state.page == Page::Timeline {
                    "events"
                } else if std::env::args_os().any(|s| s == "--raw-grid") {
                    "raw cells"
                } else {
                    "fit cells"
                },
                300. / sample.iter().sum::<f64>(),
                sample[149] * 1000.,
                sample[284] * 1000.,
                ctx.pixels_per_point()
            );
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            ctx.request_repaint();
        }
    }
}
