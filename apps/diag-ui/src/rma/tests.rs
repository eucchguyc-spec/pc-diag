//! No controller, drive probes, file dialogs, UAC or worker is invoked here.
use super::*;
use diag_model::{DeviceLiveDelta, DevicesDriversReport, RmaVolumeInfo as Volume};
use eframe::egui::{
    self, Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2,
};

fn disk(n: u32, bus: &str, c: char) -> Disk {
    Disk {
        disk_number: n,
        model: format!("Fixture-{n}"),
        serial: format!("S{n}"),
        unique_id: format!("Device-{n}"),
        size_bytes: 256 << 30,
        bus_type: bus.into(),
        is_system_disk: c == 'C',
        is_boot_disk: c == 'C',
        volumes: vec![Volume {
            drive_letter: Some(c),
            used_bytes: 10 << 30,
            is_windows: true,
            accessible: true,
            ..Default::default()
        }],
        ..Default::default()
    }
}
fn sample() -> Vec<Disk> {
    vec![
        disk(0, "NVMe", 'C'),
        disk(1, "SATA", 'D'),
        disk(2, "USB", 'E'),
        disk(3, "USB", 'F'),
    ]
}
fn configured() -> Panel {
    let mut p = Panel::default();
    p.inventory(sample());
    p.form.source = Source::Live;
    p.form.scratch = r"D:\Temp".into();
    p.form.target = Some(2);
    p
}

#[test]
fn only_source_and_target_self_tests_block_execution() {
    use diag_model::{DriveStorageReport, SelfTestRecord, SystemSnapshot};
    let mut s = State {
        page: Page::Rma,
        rma: configured(),
        ..Default::default()
    };
    for n in [0, 1, 2, 3] {
        let mut snap = SystemSnapshot::new(std::time::SystemTime::now().into(), 14, None);
        snap.storage = Some(vec![DriveStorageReport {
            device_index: n,
            self_test: Some(SelfTestRecord {
                in_progress: true,
                ..Default::default()
            }),
            ..Default::default()
        }]);
        s.snapshot = Some(snap.into());
        assert_eq!(self_test_running(&s), n == 0 || n == 2);
    }
}

#[test]
fn admin_explicit_consent_and_exact_identity_are_mandatory_even_for_preflight() {
    let mut p = configured();
    assert!(p.confirmation.is_empty());
    for text in ["", "WIPE DISK 3", "wipe disk 2", "WIPE DISK 02", "2"] {
        p.confirmation = text.into();
        assert!(p.request(true, false).is_none());
    }
    p.confirmation = " WIPE DISK 2 ".into();
    assert!(p.request(false, false).is_none());
    let check = p.request(true, true).unwrap();
    assert!(check.dry_run && check.options.offline_internal_san_policy);
    assert_eq!(check.target.unwrap().unique_id, "Device-2");
    assert!(p.confirmation.is_empty() && p.request(true, false).is_none());
    p.confirmation = "WIPE DISK 2".into();
    let run = p.request(true, false).unwrap();
    assert!(!run.dry_run && run.confirmation == "WIPE DISK 2");
    assert!(p.request(true, false).is_none());
}

#[test]
fn changed_settings_refresh_hotplug_or_navigation_invalidate_the_confirmation() {
    for change in [
        |f: &mut Form| f.target = Some(3),
        |f: &mut Form| f.source = Source::Partition(3, 'F'),
        |f: &mut Form| f.scratch = r"C:\different".into(),
        |f: &mut Form| f.sync = true,
        |f: &mut Form| f.keep = true,
        |f: &mut Form| f.offline = false,
        |f: &mut Form| f.label = "NEW".into(),
        |f: &mut Form| f.switch(Mode::Internal),
        |f: &mut Form| f.switch(Mode::Capture),
    ] {
        let mut p = configured();
        p.confirmation = "WIPE DISK 2".into();
        let before = p.form.clone();
        change(&mut p.form);
        p.changed(&before);
        assert!(p.confirmation.is_empty());
        assert!(p.request(true, false).is_none());
    }
    let mut p = configured();
    p.confirmation = "WIPE DISK 2".into();
    let mut inventory = sample();
    inventory[2].unique_id = "Replacement".into();
    p.inventory(inventory);
    assert!(p.confirmation.is_empty() && p.form.target.is_none());
    p.form.target = Some(2);
    p.confirmation = "WIPE DISK 2".into();
    p.devices_changed(&DevicesDriversReport {
        live_delta: Some(DeviceLiveDelta {
            disconnected_ids: vec![r"USBSTOR\Disk\2".into()],
            ..Default::default()
        }),
        ..Default::default()
    });
    assert!(p.stale && p.confirmation.is_empty() && p.form.target.is_none());
    let mut p = configured();
    p.confirmation = "WIPE DISK 2".into();
    p.leave();
    assert!(p.confirmation.is_empty() && !p.requested);
}

#[test]
fn mode_flags_never_leak_into_other_modes_and_capture_has_no_target() {
    let mut p = configured();
    p.form.scratch = r"C:\scratch".into();
    p.form.switch(Mode::Internal);
    assert!(!p.form.offline && !p.form.allow_internal && p.form.target.is_none());
    p.form.target = Some(1);
    p.confirmation = "WIPE DISK 1".into();
    assert!(p.request(true, false).is_none());
    p.form.allow_internal = true;
    let req = p.request(true, false).unwrap();
    assert!(
        req.options.allow_internal_target
            && !req.options.offline_internal_san_policy
            && !req.options.restore_internal_san_policy
    );
    p.form.switch(Mode::Capture);
    p.form.sync = true;
    assert!(p.request(true, false).is_none());
    p.form.output = r"D:\out.wim".into();
    let capture = p.request(true, false).unwrap();
    assert!(capture.target.is_none() && capture.confirmation.is_empty());
    assert!(!capture.options.allow_internal_target && !capture.options.sync_pc_diag_tools);
    assert_eq!(
        capture.options.keep_wim_path,
        Some(PathBuf::from(r"D:\out.wim"))
    );
    p.form.switch(Mode::Usb);
    assert!(p.form.offline && !p.form.restore && !p.form.allow_internal);
}

#[test]
fn target_cannot_host_partition_wim_scratch_or_kept_image() {
    for modify in [
        |f: &mut Form| f.source = Source::Partition(2, 'E'),
        |f: &mut Form| {
            f.source = Source::Wim;
            f.image = r"e:\install.wim".into()
        },
        |f: &mut Form| f.scratch = r"E:\Scratch".into(),
        |f: &mut Form| {
            f.keep = true;
            f.output = r"E:\new.wim".into()
        },
        |f: &mut Form| {
            f.source = Source::Wim;
            f.image = r"Z:\unknown.wim".into()
        },
        |f: &mut Form| f.source = Source::Partition(1, 'F'),
    ] {
        let mut p = configured();
        modify(&mut p.form);
        p.confirmation = "WIPE DISK 2".into();
        assert!(p.request(true, false).is_none());
    }
    let mut p = configured();
    p.form.source = Source::Wim;
    p.form.image = r"D:\Windows.wim".into();
    p.form.index = 4;
    p.confirmation = "WIPE DISK 2".into();
    let req = p.request(true, false).unwrap();
    assert!(matches!(
        req.source,
        RmaCloneSource::WimFile { image_index: 4, .. }
    ));
}

fn render(ctx: &Context, s: &mut State, events: Vec<Event>) -> egui::FullOutput {
    ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(770., 1000.))),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, s));
        },
    )
}
fn labels(frame: &egui::FullOutput) -> String {
    frame
        .shapes
        .iter()
        .filter_map(|shape| {
            let Shape::Text(t) = &shape.shape else {
                return None;
            };
            Some(t.galley.text())
        })
        .collect::<Vec<_>>()
        .join(" ")
}
#[test]
fn first_visit_is_only_a_read_only_request_and_usb_filter_is_explicit() {
    let ctx = Context::default();
    crate::theme::install(&ctx);
    let mut s = State {
        page: Page::Rma,
        ..Default::default()
    };
    render(&ctx, &mut s, vec![]);
    assert!(matches!(
        s.actions.as_slice(),
        [Action::Rma(Command::Refresh)]
    ));
    s.actions.clear();
    s.rma.inventory(sample());
    s.rma.form.source = Source::Partition(2, 'E');
    let page = render(&ctx, &mut s, vec![]);
    let text = labels(&page);
    assert!(
        text.contains("以系統管理員身分重開")
            && text.contains("Fixture-3")
            && text.contains("受保護"),
        "{text}"
    );
    assert!(!text.contains("Fixture-0") && !text.contains("Fixture-1"));
    let pos = page
        .shapes
        .iter()
        .find_map(|shape| {
            let Shape::Text(t) = &shape.shape else {
                return None;
            };
            (t.galley.text() == "Fixture-2").then(|| t.pos + t.galley.size() * 0.5)
        })
        .unwrap();
    render(&ctx, &mut s, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        render(
            &ctx,
            &mut s,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    assert!(s.rma.form.target.is_none() && s.actions.is_empty());
    s.lang = Lang::En;
    s.rma.form.switch(Mode::Internal);
    let text = labels(&render(&ctx, &mut s, vec![]));
    assert!(
        text.contains("Fixture-0") && text.contains("Restart as administrator"),
        "{text}"
    );
}

#[test]
fn internal_permission_precedes_selection_and_cannot_select_a_protected_disk() {
    let ctx = Context::default();
    crate::theme::install(&ctx);
    let mut s = State {
        page: Page::Rma,
        admin: true,
        rma: configured(),
        ..Default::default()
    };
    s.rma.form.switch(Mode::Internal);
    s.rma.form.scratch = r"C:\Scratch".into();
    let tap = |s: &mut State, label: &str| {
        let page = render(&ctx, s, vec![]);
        let pos = page
            .shapes
            .iter()
            .find_map(|shape| {
                let Shape::Text(t) = &shape.shape else {
                    return None;
                };
                (t.galley.text() == label).then(|| t.pos + t.galley.size() * 0.5)
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        render(&ctx, s, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            render(
                &ctx,
                s,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
    };
    render(&ctx, &mut s, vec![]);
    tap(&mut s, "Fixture-1");
    assert!(s.rma.form.target.is_none());
    tap(&mut s, "我允許使用內置磁碟作為清空目標");
    assert!(s.rma.form.allow_internal && s.rma.form.target.is_none());
    tap(&mut s, "Fixture-0");
    assert!(s.rma.form.target.is_none());
    tap(&mut s, "Fixture-1");
    assert_eq!(s.rma.form.target, Some(1));
    assert!(s.rma.confirmation.is_empty() && s.actions.is_empty());
}

#[test]
fn selected_disk_warns_about_unlettered_partitions_but_capture_does_not() {
    let ctx = Context::default();
    crate::theme::install(&ctx);
    let mut s = State {
        page: Page::Rma,
        admin: true,
        rma: configured(),
        ..Default::default()
    };
    for (lang, expected) in [
        (Lang::Zh, "未分配盤符"),
        (Lang::En, "without drive letters"),
    ] {
        s.lang = lang;
        let text = labels(&render(&ctx, &mut s, vec![]));
        assert!(
            text.contains(expected) && text.contains("WIPE DISK 2"),
            "{text}"
        );
        assert!(s.rma.confirmation.is_empty() && s.actions.is_empty());
    }
    s.rma.form.switch(Mode::Capture);
    let text = labels(&render(&ctx, &mut s, vec![]));
    assert!(!text.contains("without drive letters") && !text.contains("WIPE DISK"));
}

#[test]
fn preflight_renders_capacity_blockers_and_the_offline_plan() {
    let ctx = Context::default();
    crate::theme::install(&ctx);
    let mut s = State {
        page: Page::Rma,
        admin: true,
        rma: configured(),
        ..Default::default()
    };
    s.rma.finish(Box::new(RmaCloneReport {
        dry_run: true,
        source_used_bytes: Some(16 << 30),
        target_required_bytes: Some(20 << 30),
        scratch_required_bytes: Some(10 << 30),
        scratch_free_bytes: Some(5 << 30),
        temporary_letters: vec!['Z', 'Y'],
        blockers: vec!["Low scratch space".into()],
        registry_plan: diag_core::rma_clone::build_registry_patch_plan(
            RmaTargetMode::ExternalUsb,
            &RmaCloneOptions::default(),
        ),
        ..Default::default()
    }));
    let text = labels(&render(&ctx, &mut s, vec![]));
    for field in [
        "預檢未通過",
        "16.0 GiB",
        "20.0 GiB",
        "10.0 GiB",
        "5.0 GiB",
        "Z:",
        "Low scratch space",
        "離線登錄檔修正計畫",
    ] {
        assert!(text.contains(field), "{field} missing from {text}");
    }
    assert!(s.actions.is_empty());
}

#[test]
fn running_view_shows_stage_and_bounded_logs_then_blocks_after_partial_write() {
    let ctx = Context::default();
    crate::theme::install(&ctx);
    let mut s = State {
        page: Page::Rma,
        admin: true,
        job: Some(Job::Rma),
        ..Default::default()
    };
    for i in 0..400 {
        s.rma.observe(Box::new(RmaCloneProgress {
            stage: 4,
            percent: 33.5,
            elapsed_secs: 66,
            log_line: format!("DISM {i}"),
            ..Default::default()
        }));
    }
    let text = labels(&render(&ctx, &mut s, vec![]));
    assert!(
        text.contains("33.5%")
            && text.contains("00:01:06")
            && text.contains("DISM 399")
            && text.contains("安全中止"),
        "{text}"
    );
    assert_eq!(s.rma.log.len(), 256);
    s.rma.finish(Box::new(RmaCloneReport {
        cancelled: true,
        target_modified: true,
        ..Default::default()
    }));
    s.job = None;
    let text = labels(&render(&ctx, &mut s, vec![]));
    assert!(text.contains("目標磁碟已修改") && s.rma.stale);
}
