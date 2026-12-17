use super::*;
use crate::state::{Job, Lang};
use diag_core::{SurfaceCell, SurfaceMap};
use diag_model::{
    CellGrade, DiagnosticTag, DriveMediaKind, DriveStorageReport, ScanStatus, SessionReport,
    SessionSample, SessionSpikeEvent, SystemSnapshot,
};
use std::sync::Arc;

pub(super) fn fixture() -> State {
    let mut snapshot = SystemSnapshot::new(SessionSample::default().timestamp_utc, 14, None);
    snapshot.storage = Some(
        [1, 3, 7]
            .map(|device_index| DriveStorageReport {
                device_index,
                media_kind: DriveMediaKind::Nvme,
                model: "Example NVMe 2 TB PCIe x4".into(),
                tags: if device_index == 7 {
                    vec![DiagnosticTag::MediaHealth]
                } else {
                    vec![]
                },
                ..Default::default()
            })
            .to_vec(),
    );
    let surface = SurfaceMap {
        drive_index: 7,
        model: "Example NVMe".into(),
        media_kind: DriveMediaKind::Nvme,
        elapsed_ms: 810_000,
        mode: Default::default(),
        status: ScanStatus::Scanning,
        sector_size: Some(512),
        cooling: false,
        map_version: 1,
        cells: (0..120_000)
            .map(|i| SurfaceCell {
                first_lba: i * 32_768,
                last_lba: (i + 1) * 32_768 - 1,
                grade: CellGrade::Good,
                max_read_ms: Some(0.1),
                reverified: false,
            })
            .collect(),
        bytes_total: 2_000_000_000_000,
        bytes_processed: 1_000_000_000_000,
        bytes_scanned: 1_000_000_000_000,
        speed_mbps: 1234.5,
        temperature_c: Some(45),
        reverified_false_positives: 10,
        p50_ms: Some(1.2),
        p95_ms: Some(2.3),
    };
    let report = SessionReport {
        samples: (0..1200)
            .map(|i| SessionSample {
                offset_ms: i * 100,
                fps_avg: (i % 30 != 0).then_some(79.),
                cpu_total_pct: 43.,
                dpc_time_pct: Some(1.),
                gpu_3d_pct: Some(71.),
                ..Default::default()
            })
            .collect(),
        spikes: (0..1200)
            .step_by(10)
            .map(|i| SessionSpikeEvent {
                offset_ms: i * 100,
                tags: vec![DiagnosticTag::FrameTimeSpike],
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    State {
        snapshot: Some(Arc::new(snapshot)),
        surface: Some(Arc::new(surface)),
        recording: Some(Arc::new(report)),
        ..Default::default()
    }
}

#[test]
fn narrow_window_supports_live_and_completed_reports_in_both_languages() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut s = fixture();
    let mut charts = Charts::default();
    for lang in [Lang::En, Lang::Zh] {
        s.lang = lang;
        for page in [Page::Storage, Page::Session] {
            s.page = page;
            s.job = None;
            s.focus = Some(if page == Page::Storage {
                DiagnosticTag::MediaHealth
            } else {
                DiagnosticTag::FrameTimeSpike
            });
            for (busy, offset) in [(false, 0.), (true, 0.), (true, 435.)] {
                s.job = busy.then_some(if page == Page::Storage {
                    Job::Scan
                } else {
                    Job::Session
                });
                s.paused = s.job == Some(Job::Scan);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960., 560.),
                    )),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.set_width(740.);
                        egui::ScrollArea::vertical()
                            .id_salt(page)
                            .auto_shrink([false, false])
                            .vertical_scroll_offset(offset)
                            .show(ui, |ui| {
                                let width = ui.available_width();
                                charts.show(ui, &mut s);
                                let used = ui.min_rect().width();
                                assert!(
                                    used <= width + 2.,
                                    "{page:?} {lang:?} needs {used} px with {width} px available"
                                );
                            });
                    });
                });
                assert_eq!(s.drive, Some(7));
                assert!(s.actions.is_empty());
                assert!(s.focus.is_none());
            }
        }
    }
}

// Exercise both renderers and the real CPU tessellator. Frame timings are
// informative, never a machine-dependent CI threshold.
#[test]
fn surface_240_frames_keep_both_views_bounded_and_texture_free() {
    use std::time::Instant;
    let mut s = fixture();
    s.drive = Some(7);
    s.page = Page::Storage;
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut charts = Charts::default();
    let mut costs = Vec::new();
    let mut uploads = 0;
    for n in 0..240 {
        if n == 120 {
            charts.surface.set_raw_for_probe();
        }
        if n % 12 == 0 {
            Arc::make_mut(s.surface.as_mut().unwrap()).map_version += 1;
        }
        let start = Instant::now();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1300., 1450.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| charts.show(ui, &mut s));
            },
        );
        uploads += output
            .textures_delta
            .set
            .iter()
            .filter(|(_, img)| img.image.size() == [600, 200])
            .count();
        let tiles = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Mesh(mesh) => Some(mesh.vertices.len()),
                _ => None,
            })
            .max()
            .unwrap_or_default();
        assert!(
            (10_000..65_000).contains(&tiles),
            "expected a bounded grid mesh, got {tiles}"
        );
        std::hint::black_box(ctx.tessellate(output.shapes, output.pixels_per_point));
        costs.push(start.elapsed().as_micros());
    }
    costs.sort_unstable();
    eprintln!(
        "surface 120000 cells / 240 frames CPU p50={} us p95={} us uploads={uploads}",
        costs[119], costs[227]
    );
    assert_eq!(uploads, 0);
}
