use super::*;
use diag_model::TimelineCluster;
use egui::{Context, Event, Modifiers, PointerButton, RawInput, Rect, pos2, vec2};
use std::time::{Duration, UNIX_EPOCH};

fn record(time: i64, lane: Lane, kind: Kind) -> Entry {
    Entry {
        timestamp_utc: (UNIX_EPOCH + Duration::from_millis(time as u64)).into(),
        id: format!("{time}"),
        source: "Kernel-Power 41".to_owned(),
        code: Some("KP41".to_owned()),
        summary: "Source detail".repeat(12),
        details: [
            ("BugcheckCode", "0"),
            ("PowerButtonTimestamp", "0"),
            ("SleepInProgress", "0"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into(),
        lane,
        kind,
        ..Default::default()
    }
}
fn sample() -> Report {
    let rows = vec![
        record(HOUR, Lane::BootPower, Kind::Activity),
        record(HOUR + 3_400, Lane::StorageIo, Kind::Warning),
        record(12 * HOUR, Lane::BootPower, Kind::Error),
        record(20 * HOUR, Lane::DriverService, Kind::Activity),
    ];
    let clusters = [(0, 1), (2, 2), (3, 3)]
        .into_iter()
        .enumerate()
        .map(|(index, (a, b))| TimelineCluster {
            index,
            start_utc: rows[a].timestamp_utc,
            end_utc: rows[b].timestamp_utc,
            entry_count: b - a + 1,
            ..Default::default()
        })
        .collect();
    Report {
        entries: rows,
        clusters,
        lookback_days: 1,
        ..Default::default()
    }
}
fn snapshot() -> SystemSnapshot {
    let mut snapshot = SystemSnapshot::new(
        (UNIX_EPOCH + Duration::from_millis(DAY as u64)).into(),
        1,
        None,
    );
    snapshot.timeline = Some(sample());
    snapshot
}

#[test]
fn compact_lanes_do_not_reflow_when_the_window_moves() {
    let r = sample();
    let mut page = Timeline {
        window: Window::new(&r, DAY),
        compact_lanes: Some(true),
        ..Default::default()
    };
    page.rebuild(&r);
    let count = page.displayed_lanes();
    assert!(count > 0 && count < N);
    page.window.place(HOUR, 1000);
    assert_eq!(page.displayed_lanes(), count);
    page.compact_lanes = Some(false);
    assert_eq!(page.displayed_lanes(), N);
}

#[test]
fn timeline_context_reveals_hidden_anchor_and_search_keeps_neighbours() {
    let mut r = sample();
    r.entries[0].event_record_id = Some(6947);
    r.entries[0].channel = Some("System".into());
    r.entries[1].event_record_id = Some(69470);
    let mut page = Timeline {
        window: Window::new(&r, DAY),
        ..Default::default()
    };
    page.hidden[r.entries[0].lane as usize] = true;
    page.errors = true;
    page.rebuild(&r);
    assert!(!page.index.rows.contains(&0));
    page.reveal_context(&r, 0);
    assert_eq!(page.anchor, Some(0));
    assert_eq!(page.scroll, Some(0));
    assert!(page.window.contains(ms(&r.entries[0])));
    assert_eq!(page.index.rows.len(), r.entries.len());
    page.search.text = "SYSTEM kernel #6947".into();
    page.refresh_hits(&r);
    assert_eq!(page.hits, [0]);
    assert_eq!(page.index.rows.len(), r.entries.len());
    page.hidden[r.entries[0].lane as usize] = true;
    page.rebuild(&r);
    assert!(page.hits.is_empty());
    page.reveal_anchor(&r, 0, HOUR);
    assert_eq!(page.selected, Some(0));
    assert_eq!(page.hits, [0]);
    page.reveal_context(&r, usize::MAX);
    assert_eq!(page.anchor, Some(0));
}

#[test]
fn navigation_tracks_visible_groups_without_moving_a_hidden_anchor() {
    let r = sample();
    let mut page = Timeline {
        window: Window::new(&r, DAY),
        ..Default::default()
    };
    page.rebuild(&r);
    assert_eq!(page.cluster, 2);
    page.jump(1, &r.entries);
    assert_eq!(page.index.visible(&r.entries, page.window), 2..3);
    page.pick(2, true);
    page.pick(0, false);
    assert_eq!(page.anchor, Some(2));
    assert_eq!(page.cluster, 0);
    page.jump(0, &r.entries);
    assert_eq!(page.index.visible(&r.entries, page.window), 0..2);
    page.jump(2, &r.entries);
    assert_eq!(page.index.visible(&r.entries, page.window), 3..4);
    page.errors = true;
    page.rebuild(&r);
    assert_eq!(page.index.rows, [1, 2]);
    assert_eq!(page.index.groups.len(), 2);
    page.hidden[Lane::BootPower as usize] = true;
    page.rebuild(&r);
    assert_eq!(page.index.rows, [1]);
    assert_eq!(page.index.groups.len(), 1);
    assert_eq!(page.anchor, Some(2));
    page.jump(0, &r.entries);
    assert!(page.window.contains(HOUR + 3_400));
    assert!(!page.window.contains(12 * HOUR));
}

#[test]
fn zoom_tracks_pointer_and_pan_stops_at_snapshot_edges() {
    let mut w = Window::new(&sample(), DAY);
    w.wheel(0.25, 125.);
    assert!(w.span < DAY);
    assert!((w.fraction(DAY / 4) - 0.25).abs() < 0.00001);
    w.drag(2.);
    assert_eq!(w.start, 0);
    w.drag(-2.);
    assert_eq!(w.end(), DAY);
    w.preset(HOUR, None);
    assert_eq!((w.start, w.end()), (23 * HOUR, DAY));
    for _ in 0..20 {
        w.wheel(0.5, 1000.);
    }
    assert_eq!(w.span, 1000);
    w.preset(30 * DAY, None);
    assert_eq!((w.start, w.end()), (0, DAY));
}

#[test]
fn dense_lane_retains_errors_and_limits_draws_to_screen_columns() {
    let mut r = Report {
        lookback_days: 30,
        ..Default::default()
    };
    for n in 0..120_000 {
        let kind = match n {
            5 => Kind::Warning,
            7 => Kind::Error,
            _ => Kind::Activity,
        };
        r.entries.push(Entry {
            timestamp_utc: (UNIX_EPOCH + Duration::from_secs(20 * n)).into(),
            kind,
            ..Default::default()
        });
    }
    let mut index = Index::default();
    index.rebuild(&r, &[false; N], false);
    let mut w = Window::new(&r, 30 * DAY);
    let mut markers = Vec::new();
    let lane = &index.lanes[0];
    assert_eq!(lane.visit(w, 200, |row, n| markers.push((row, n))), 120_000);
    assert!(markers.len() <= 201);
    assert_eq!(markers[0].0, 7);
    assert_eq!(markers.iter().map(|x| x.1).sum::<usize>(), index.rows.len());
    w.place(2 * HOUR, HOUR);
    let mut hit = vec![];
    lane.visit(w, 200, |i, _| hit.push(i));
    assert_eq!(hit, (270..=450).collect::<Vec<_>>());
    assert_eq!(index.visible(&r.entries, w), 270..451);
}

#[test]
fn canvas_sets_t0_and_rows_open_details_without_changing_t0() {
    let ctx = Context::default();
    theme::install(&ctx);
    let snap = snapshot();
    let r = snap.timeline.as_ref().unwrap();
    let mut page = Timeline {
        window: Window::new(r, DAY),
        ..Default::default()
    };
    page.rebuild(r);
    for table in [false, true] {
        // 1000 pt plot, T0 at 12 UTC. The newest record is table row zero.
        let pos = if table {
            pos2(96., 42.)
        } else {
            pos2(628., 37.)
        };
        for events in [
            vec![Event::PointerMoved(pos)],
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        ] {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1135., 800.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            if table {
                                page.table(ui, Lang::En, &r.entries);
                            } else {
                                page.canvas(ui, Lang::En, &snap, &r.entries);
                            }
                        });
                },
            );
        }
        assert_eq!(page.anchor, Some(2));
        assert_eq!(page.selected, Some(if table { 3 } else { 2 }));
    }
}

#[test]
fn bilingual_split_view_fits_narrow_screen_and_releases_previous_snapshot() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut source = snapshot();
    let row = &mut source.timeline.as_mut().unwrap().entries[2];
    row.channel = Some("Microsoft-Windows-Kernel-PnP/Configuration".into());
    row.event_record_id = Some(u64::MAX);
    row.details
        .insert("DeviceInstanceId".to_owned(), "DEVICE".repeat(800));
    row.summary = "A".repeat(256);
    let mut state = State {
        snapshot: Some(Arc::new(source)),
        ..Default::default()
    };
    let mut page = Timeline::default();
    let render = |page: &mut Timeline, state: &mut State, width: f32| {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(width, 800.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            page.show(ui, state);
                            let used = ui.min_rect().width();
                            assert!(used <= width + 2., "{used} > {width} in {:?}", state.lang);
                        });
                    });
            },
        );
    };
    render(&mut page, &mut state, 1060.);
    page.pick(2, true);
    let span = page.window.span;
    let copy = state.snapshot.clone();
    Arc::make_mut(state.snapshot.as_mut().unwrap()).devices_drivers = Some(Default::default());
    assert!(!Arc::ptr_eq(
        copy.as_ref().unwrap(),
        state.snapshot.as_ref().unwrap()
    ));
    render(&mut page, &mut state, 1060.);
    assert_eq!(page.anchor, Some(2));
    assert_eq!(page.selected, Some(2));
    assert_eq!(page.window.span, span);
    for width in [712., 770., 1060.] {
        for lang in [Lang::Zh, Lang::En] {
            state.lang = lang;
            render(&mut page, &mut state, width);
        }
    }
    let mut fresh = snapshot();
    fresh.timeline = Some(Report::default());
    state.snapshot = Some(Arc::new(fresh));
    render(&mut page, &mut state, 770.);
    assert_eq!(page.anchor, None);
    assert!(page.index.rows.is_empty());
    assert!(state.actions.is_empty());
}

#[test]
fn native_file_and_record_actions_use_distinct_targets_without_changing_t0() {
    use diag_model::NativeJumpTarget;
    let ctx = Context::default();
    theme::install(&ctx);
    let mut r = sample();
    let path = r"C:\Windows\LiveKernelReports\WATCHDOG\display timeout.dmp";
    r.entries[3].id = "ef08".into();
    r.entries[3].channel = Some("System".into());
    r.entries[3].event_record_id = Some(48219);
    r.entries[3]
        .details
        .insert("FilePath".into(), "unrelated.dmp".into());
    r.entries[2].id = "d320".into();
    r.entries[2].details.insert("FilePath".into(), path.into());
    let mut page = Timeline {
        window: Window::new(&r, DAY),
        ..Default::default()
    };
    page.rebuild(&r);
    for (y, target, selection) in [
        (
            115.,
            NativeJumpTarget::FileInExplorer { path: path.into() },
            None,
        ),
        (
            69.,
            NativeJumpTarget::event_record("System", 48219),
            Some(3),
        ),
    ] {
        crate::views::native::click(&ctx, pos2(635., y), |ui| {
            page.table(ui, Lang::En, &r.entries);
        });
        assert_eq!(crate::jump::take(&ctx), Some(target));
        assert_eq!((page.selected, page.anchor), (selection, None));
    }
}

#[test]
fn adjacent_6008_and_kp41_actions_follow_the_clicked_record_then_the_detail_selection() {
    use diag_model::NativeJumpTarget;
    // The newer event has a lower record ID. In Errors Only mode the two
    // visible rows are adjacent despite an intervening activity in the index.
    let event = |at: &str, source: &str, code: &str, id| Entry {
        timestamp_utc: at.parse().unwrap(),
        id: format!("e{id}"),
        source: source.into(),
        code: Some(code.into()),
        channel: Some("System".into()),
        event_record_id: Some(id),
        lane: Lane::BootPower,
        kind: Kind::Error,
        ..Default::default()
    };
    let report = Report {
        entries: vec![
            event(
                "2025-03-04T04:12:43.6432888Z",
                "Kernel-Power 41",
                "KP41",
                7247,
            ),
            Entry {
                timestamp_utc: "2025-03-04T04:12:45Z".parse().unwrap(),
                kind: Kind::Activity,
                ..Default::default()
            },
            event(
                "2025-03-04T04:12:50.5303632Z",
                "EventLog 6008",
                "EventLog 6008",
                7213,
            ),
        ],
        ..Default::default()
    };
    for (width, lang) in [(960., Lang::Zh), (1460., Lang::En)] {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut page = Timeline {
            window: Window::new(&report, ms(&report.entries[2])),
            errors: true,
            ..Default::default()
        };
        page.rebuild(&report);
        page.pick(0, true);
        page.pick(2, false);
        let frame = |page: &mut Timeline, events| {
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(width, 890.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            page.table(ui, lang, &report.entries);
                        });
                },
            )
        };
        let newer = lang.t("開啟 #7213", "Open #7213");
        let older = lang.t("開啟 #7247", "Open #7247");
        let detail = lang.t("事件檢視器", "Event Viewer");
        let exact = lang.t("只看這筆", "Exact event");
        let copy = lang.t("複製記錄號", "Copy RecordID");
        for (label, selected, id, radius) in [
            (copy, 2, 7213, 0),
            (detail, 2, 7213, 5),
            (older, 0, 7247, 5),
            (copy, 0, 7247, 0),
            (exact, 0, 7247, 0),
            (newer, 2, 7213, 5),
            (exact, 2, 7213, 0),
        ] {
            let out = frame(&mut page, vec![]);
            // Find the actual painted targets. The header and the detail
            // action both say Event Viewer, so choose the rightmost match.
            let point = |text: &str| {
                out.shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == text => {
                            assert!(!t.galley.elided, "Truncated {text} at {width}");
                            Some(t.pos + vec2(5., 5.))
                        }
                        _ => None,
                    })
                    .max_by(|a, b| a.x.total_cmp(&b.x))
                    .unwrap_or_else(|| panic!("Missing {text} at {width}"))
            };
            assert!(point(newer).y < point(older).y);
            let shown = report.entries[page.selected.unwrap()]
                .event_record_id
                .unwrap();
            assert!(point(&format!("System  ·  RecordID #{shown}")).x > point(newer).x);
            let pos = point(label);
            let press = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            for input in [Event::PointerMoved(pos), press(true)] {
                frame(&mut page, vec![input]);
            }
            let released = frame(&mut page, vec![press(false)]);
            if label == copy {
                assert!(released.platform_output.commands.iter().any(|command|
                    matches!(command, egui::OutputCommand::CopyText(value) if value == &id.to_string())));
                assert_eq!(crate::jump::take(&ctx), None);
                assert_eq!((page.selected, page.anchor), (Some(selected), Some(0)));
                continue;
            }
            assert_eq!(
                crate::jump::take(&ctx),
                Some(NativeJumpTarget::EventRecord {
                    channel: "System".into(),
                    record_id: id,
                    context_radius: radius
                }),
                "{label} at {width}"
            );
            assert_eq!(crate::jump::take(&ctx), None);
            assert_eq!((page.selected, page.anchor), (Some(selected), Some(0)));
        }
    }
}
