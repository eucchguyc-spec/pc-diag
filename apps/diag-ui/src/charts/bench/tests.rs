use super::*;

#[test]
fn binary_size_and_total_write_include_prefill() {
    let c = BenchConfig {
        mode: BenchMode::ReadWrite,
        ..Default::default()
    };
    assert_eq!(write_budget(&c, false), "21 GiB");
    assert_eq!(write_budget(&c, true), "6 GiB");
    assert_eq!(write_budget(&BenchConfig::default(), false), "0 B");
}

use diag_model::{BenchMetric, BenchProfileResult};
use egui::{Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

fn mount(root: &str) -> DriveVolume {
    DriveVolume {
        root: root.into(),
        total_bytes: 931 << 30,
        free_bytes: 686 << 30,
    }
}

#[test]
fn unhealthy_and_unmounted_drives_never_inherit_write_consent() {
    let mut view = BenchView::default();
    let mut d = DriveStorageReport::default();
    let disks = [mount(r"C:\")];
    assert_eq!(volume_label(&disks[0]), r"C:\ · 26% (245 / 931 GiB)");
    view.sync(&d, None);
    assert_eq!(view.config.mode, BenchMode::ReadOnlyRaw);
    view.sync(&d, Some(&disks));
    assert_eq!(view.config.mode, BenchMode::ReadWrite);
    d.tags.push(DiagnosticTag::MediaHealth);
    view.sync(&d, Some(&disks));
    assert_eq!(view.config.mode, BenchMode::ReadOnlyRaw);
    assert_eq!(view.config.volume_root, None);
    view.config.mode = BenchMode::ReadWrite;
    view.config.volume_root = Some(disks[0].root.clone());
    view.sync(&d, Some(&disks));
    assert_eq!(view.config.mode, BenchMode::ReadWrite);
    d.serial = "changed".into();
    view.sync(&d, Some(&disks));
    assert_eq!(view.config.mode, BenchMode::ReadOnlyRaw);
    d.tags.clear();
    view.sync(&d, Some(&disks));
    assert_eq!(view.config.mode, BenchMode::ReadWrite);
    view.sync(&d, Some(&[mount(r"D:\")]));
    assert_eq!(view.config.mode, BenchMode::ReadOnlyRaw);
    view.sync(&d, Some(&[]));
    assert_eq!(view.config.volume_root, None);
}

#[test]
fn reload_preserves_read_only_and_rechecks_the_selected_mount() {
    let mut view = BenchView::default();
    let disk = DriveStorageReport::default();
    let volumes = [mount(r"C:\"), mount(r"F:\")];
    view.sync(&disk, Some(&volumes));
    view.config.volume_root = Some(volumes[1].root.clone());
    view.sync(&disk, None);
    view.sync(&disk, Some(&volumes));
    assert_eq!(view.config.volume_root.as_deref(), Some(r"F:\"));
    view.sync(&disk, None);
    view.sync(&disk, Some(&volumes[..1]));
    assert_eq!(view.config.mode, BenchMode::ReadOnlyRaw);
    assert!(view.config.volume_root.is_none());
    view.sync(&disk, None);
    view.sync(&disk, Some(&volumes));
    assert_eq!(view.config.mode, BenchMode::ReadOnlyRaw);
    assert!(view.config.volume_root.is_none());
}

#[test]
fn matrix_does_not_mix_runs_and_unit_changes_keep_original_measurements() {
    let mut cfg = BenchConfig::default();
    let previous = BenchConfig {
        temp_limit_c: Some(70),
        single_profile: Some(BenchProfileKind::Rnd4KQ1T1),
        ..cfg.clone()
    };
    assert!(compatible(&cfg, &previous));
    cfg.mode = BenchMode::ReadWrite;
    cfg.volume_root = Some("C:\\".into());
    assert!(!compatible(&cfg, &previous));
    assert!(!compatible(
        &cfg,
        &BenchConfig {
            volume_root: Some("D:\\".into()),
            ..cfg.clone()
        }
    ));
    assert!(!compatible(
        &cfg,
        &BenchConfig {
            passes: 1,
            ..cfg.clone()
        }
    ));
    assert!(!compatible(
        &cfg,
        &BenchConfig {
            data_pattern: BenchDataPattern::ZeroFill,
            ..cfg.clone()
        }
    ));
    let m = BenchMetric {
        mb_per_sec: 4096.,
        iops: 1e6,
        latency_avg_us: 8.25,
        ..Default::default()
    };
    assert_eq!(
        metrics::Unit::ALL.map(|u| u.value(&m)),
        [4096., 4.096, 1e6, 8.25]
    );
    let live = BenchProgress {
        mb_per_sec: 4096.,
        ..Default::default()
    };
    assert_eq!(
        metrics::Unit::Iops.live(&live, BenchProfileKind::Rnd4KQ32T16),
        Some(1e6)
    );
    assert_eq!(
        metrics::Unit::Us.live(&live, BenchProfileKind::Rnd4KQ32T16),
        None
    );
}

#[test]
fn clipboard_does_not_emit_write_measurements_in_raw_mode() {
    let report = DriveBenchmarkReport {
        drive_model: "Example\nDisk".into(),
        profiles: vec![BenchProfileResult {
            actual_threads: 1,
            read: Some(BenchMetric {
                mb_per_sec: 2429.01,
                iops: 1220.,
                ..Default::default()
            }),
            write: Some(BenchMetric {
                mb_per_sec: 557.25,
                ..Default::default()
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    let text = clipboard(&report);
    assert!(text.contains("Example Disk"));
    assert!(text.contains("2429.01 MB/s"));
    assert!(text.contains("[Write]") && !text.contains("557.25"));
}

// No storage/controller instance exists here. Clicks can only enqueue actions.
struct Panel {
    ctx: Context,
    s: State,
    d: DriveStorageReport,
    view: BenchView,
}

impl Panel {
    fn new(lang: Lang) -> Self {
        let ctx = Context::default();
        theme::install(&ctx);
        Self {
            ctx,
            s: State {
                volumes: Some((0, vec![mount(r"C:\")])),
                lang,
                ..Default::default()
            },
            d: DriveStorageReport::default(),
            view: BenchView::default(),
        }
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(756., 560.))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(740.);
                    self.view.show(ui, &mut self.s, &self.d);
                    assert!(
                        ui.min_rect().width() <= 742.,
                        "overflow {:?}",
                        ui.min_rect()
                    );
                });
            },
        )
    }
    fn point(&mut self, caption: &str) -> Pos2 {
        let output = self.frame(vec![]);
        let mut labels = vec![];
        for shape in &output.shapes {
            if let Shape::Text(t) = &shape.shape {
                let label = t.galley.text();
                labels.push(label);
                if label == caption {
                    assert!(!t.galley.elided, "Truncated {caption}");
                    let pos = t.pos + t.galley.size() * 0.5;
                    assert!(shape.clip_rect.contains(pos), "Clipped {caption}");
                    return pos;
                }
            }
        }
        panic!("Missing {caption} in {labels:?}")
    }
    fn click(&mut self, label: &str) {
        let pos = self.point(label);
        let mouse = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        for event in [Event::PointerMoved(pos), mouse(true), mouse(false)] {
            self.frame(vec![event]);
        }
        self.frame(vec![]);
    }
}

#[test]
fn single_click_selects_one_profile_and_scan_blocks_start_in_both_languages() {
    for l in [Lang::Zh, Lang::En] {
        let mut p = Panel::new(l);
        let center_y = p.point(l.t("全部測試", "All")).y;
        assert!(
            (center_y - 38.).abs() < 3.,
            "All caption not centered ({center_y})"
        );
        p.click("SEQ128K");
        assert!(matches!(
            p.s.actions.pop(),
            Some(Action::StartBenchmark(BenchConfig {
                single_profile: Some(BenchProfileKind::Seq128KQ32T1),
                ..
            }))
        ));
        p.click(l.t("全部測試", "All"));
        assert!(matches!(
            p.s.actions.pop(),
            Some(Action::StartBenchmark(BenchConfig {
                single_profile: None,
                ..
            }))
        ));
        p.s.job = Some(Job::Scan);
        p.click("Q32T16");
        p.click(l.t("掃描進行中", "Scanning"));
        assert!(p.s.actions.is_empty());
        p.s.job = Some(Job::Benchmark);
        p.s.bench_progress = Some(Box::new(BenchProgress {
            profile: Some(BenchProfileKind::Rnd4KQ32T16),
            pass: 2,
            passes: 5,
            mb_per_sec: 6800.25,
            ..Default::default()
        }));
        p.point("Pass 2/5  ·  6800.25 MB/s");
        p.click("GB/s");
        p.point("6.800");
        p.click(l.t("停止", "Stop"));
        assert!(matches!(p.s.actions.pop(), Some(Action::StopBenchmark)));
    }
}

#[test]
fn low_space_blocks_all_and_single_tests_but_keeps_recheck_and_raw_mode_enabled() {
    for l in [Lang::En, Lang::Zh] {
        let mut p = Panel::new(l);
        p.s.drive = Some(0);
        p.d.capacity_bytes = 4 << 30;
        p.s.volumes.as_mut().unwrap().1[0].free_bytes = (1536 << 20) - 1;
        p.click(l.t("全部測試", "All"));
        p.click("SEQ128K");
        assert!(p.s.actions.is_empty());
        p.click(l.t("更新分區", "Refresh volumes"));
        assert!(matches!(p.s.actions.pop(), Some(Action::ListVolumes(0))));
        p.s.volumes.as_mut().unwrap().1[0].free_bytes += 1;
        p.click("SEQ128K");
        assert!(matches!(
            p.s.actions.pop(),
            Some(Action::StartBenchmark(BenchConfig {
                mode: BenchMode::ReadWrite,
                ..
            }))
        ));
        p.s.volumes.as_mut().unwrap().1[0].free_bytes = 0;
        p.view.config.mode = BenchMode::ReadOnlyRaw;
        p.click(l.t("全部測試", "All"));
        assert!(matches!(
            p.s.actions.pop(),
            Some(Action::StartBenchmark(BenchConfig {
                mode: BenchMode::ReadOnlyRaw,
                ..
            }))
        ));
        p.view.config.test_size_mib = 8192;
        p.click("SEQ128K");
        p.click(l.t("全部測試", "All"));
        assert!(p.s.actions.is_empty());
    }
}

#[test]
fn manual_mode_change_is_required_on_unhealthy_media_and_realworld_has_two_rows() {
    let mut p = Panel::new(Lang::Zh);
    p.d.tags.push(DiagnosticTag::MediaHealth);
    p.click("全部測試");
    assert!(matches!(
        p.s.actions.pop(),
        Some(Action::StartBenchmark(BenchConfig {
            mode: BenchMode::ReadOnlyRaw,
            volume_root: None,
            ..
        }))
    ));
    p.click("僅讀取 (零寫入)");
    p.click("標準讀寫");
    p.click("Default");
    p.click("RealWorld");
    p.click("全部測試");
    let Some(Action::StartBenchmark(c)) = p.s.actions.pop() else {
        panic!("missing action")
    };
    assert_eq!(c.mode, BenchMode::ReadWrite);
    assert_eq!(c.volume_root.as_deref(), Some(r"C:\"));
    assert_eq!(
        c.profiles(),
        [BenchProfileKind::Seq1MQ1T1, BenchProfileKind::Rnd4KQ1T1]
    );
}
