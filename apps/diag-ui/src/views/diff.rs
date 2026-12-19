use super::*;
use diag_model::{HardwareChange, SnapshotDiff};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod preview;

#[derive(Default)]
pub(super) struct Diff {
    selected: Option<usize>,
    module: Option<usize>,
    previous: [Option<PathBuf>; 2],
    search: crate::find::Search,
    matching: Vec<usize>,
    last_language: Option<Lang>,
    previews: BTreeMap<usize, Change>,
    detail: Option<(usize, bool, Change)>,
}

fn recent_pair(files: &[PathBuf]) -> Option<[Option<PathBuf>; 2]> {
    let mut items = files.iter().filter(|p| {
        p.file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.starts_with("snapshot-") && v.ends_with(".json"))
    });
    let newest = items.next()?;
    let older = items.find(|p| p != &newest)?;
    Some([Some(older.clone()), Some(newest.clone())])
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl Diff {
    pub(super) fn show(&mut self, ui: &mut Ui, s: &mut State) {
        let l = s.lang;
        theme::title(ui, l.t("快照比較", "Snapshot diff"));
        ui.add_space(8.);
        ui.add_enabled_ui(!s.busy(), |ui| {
            ui.columns(2, |cols| {
                for (i, col) in cols.iter_mut().enumerate() {
                    theme::section().show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            theme::badge(
                                ui,
                                if i == 0 { "A" } else { "B" },
                                if i == 0 { MUTED } else { BLUE },
                            );
                            section(
                                ui,
                                if i == 0 {
                                    l.t("原始快照", "Before")
                                } else {
                                    l.t("比較快照", "After")
                                },
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button(l.t("選取檔案", "Browse…")).clicked() {
                                    s.send(Action::PickSnapshot(i));
                                }
                            });
                        });
                        let title = s.inputs[i]
                            .as_deref()
                            .map(name)
                            .unwrap_or_else(|| l.t("選取快照", "Select snapshot").into());
                        let result = egui::ComboBox::from_id_salt(("diff-picker", i))
                            .width(ui.available_width())
                            .truncate()
                            .selected_text(RichText::new(title).monospace())
                            .show_ui(ui, |ui| {
                                if s.files.is_empty() {
                                    theme::label(ui, l.t("沒有 JSON 快照", "No JSON snapshots"));
                                }
                                for path in &s.files {
                                    if ui
                                        .selectable_label(
                                            s.inputs[i].as_ref() == Some(path),
                                            RichText::new(name(path)).monospace(),
                                        )
                                        .on_hover_text(path.display().to_string())
                                        .clicked()
                                    {
                                        s.inputs[i] = Some(path.clone());
                                        s.diff = None;
                                    }
                                }
                            });
                        if let Some(path) = &s.inputs[i] {
                            result.response.on_hover_text(path.display().to_string());
                        }
                    });
                }
            });
            let same = s.inputs[0].is_some() && s.inputs[0] == s.inputs[1];
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!same && s.inputs.iter().all(Option::is_some), |ui| {
                    if theme::primary(ui, l.t("開始比較", "Compare")).clicked() {
                        self.selected = None;
                        self.last_language = None;
                        s.diff = None;
                        s.send(Action::Compare);
                    }
                });
                if ui.button(l.t("對調", "Swap")).clicked() {
                    s.inputs.swap(0, 1);
                    s.diff = None;
                }
                if let Some(pair) = recent_pair(&s.files)
                    && ui
                        .button(l.t("最近兩份快照", "Latest two snapshots"))
                        .on_hover_text(l.t(
                            "按檔案修改時間，較早的放在 A，略過 FPS 錄製",
                            "Sort by file modification time, older in A, skipping FPS recordings",
                        ))
                        .clicked()
                {
                    s.inputs = pair;
                    s.diff = None;
                }
                if ui.button(l.t("重新整理清單", "Refresh list")).clicked() {
                    s.send(Action::ListSnapshots);
                }
                theme::label(ui, &format!("{} JSON", s.files.len()));
            });
            if same {
                theme::label(
                    ui,
                    l.t(
                        "A、B 為同一檔案，請選擇另一份快照。",
                        "A and B are the same file. Select a different snapshot.",
                    ),
                );
            }
        });
        if self.previous != s.inputs {
            self.previous = s.inputs.clone();
            self.selected = None;
            self.module = None;
            self.search.text.clear();
            self.last_language = None;
        }
        theme::group_gap(ui);
        let Some(d) = &s.diff else {
            self.previews.clear();
            self.detail = None;
            self.last_language = None;
            theme::section().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(35.);
                    if s.job == Some(Job::Diff) {
                        ui.spinner();
                        theme::label(ui, l.t("比較中", "Comparing"));
                    } else {
                        theme::icon(ui, Page::Diff, MUTED);
                        theme::label(ui, l.t("尚未比較快照", "No comparison yet"));
                    }
                    ui.add_space(35.);
                });
            });
            return;
        };
        if let Some(scope) = &d.event_scope {
            let clock = crate::clock::get(ui);
            ui.horizontal_wrapped(|ui| {
                for (label, time, days, partial) in [
                    (
                        "A",
                        scope.old_capture_utc,
                        scope.old_days,
                        scope.old_partial,
                    ),
                    (
                        "B",
                        scope.new_capture_utc,
                        scope.new_days,
                        scope.new_partial,
                    ),
                ] {
                    theme::mono(
                        ui,
                        &format!(
                            "{label}  {}  ·  {days}d",
                            clock.tagged(time, "%Y-%m-%d %H:%M")
                        ),
                    );
                    if partial {
                        theme::notice(ui, AMBER, l.t("來源不完整", "Partial coverage"));
                    }
                }
            });
            if scope.new_capture_utc < scope.old_capture_utc {
                theme::notice(
                    ui,
                    AMBER,
                    l.t(
                        "B 早於 A。可按「對調」按時間正序比較。",
                        "B predates A. Swap the files to compare chronologically.",
                    ),
                );
            }
            if scope.old_days != scope.new_days || scope.old_partial || scope.new_partial {
                theme::notice(ui,AMBER,l.t("兩份記錄的覆蓋範圍可能不同。B 多出的歷史事故會標示為「既有」，次數差異不代表故障率變化。",
                    "Coverage may differ. Older incidents only visible in B are marked historical. Count changes do not measure failure rates."));
            }
        }
        changes(ui, l, d, self);
    }
}

#[derive(Clone)]
struct Change {
    category: String,
    target: String,
    field: String,
    old: Option<String>,
    new: Option<String>,
}

fn count(l: Lang, name: &str, delta: i64, before: Option<u32>, after: Option<u32>) -> Change {
    Change {
        category: l.t("事件", "Events").into(),
        target: name.into(),
        field: format!("{}  {delta:+}", l.t("次數", "Count")),
        old: before.map(|v| v.to_string()),
        new: after.map(|v| v.to_string()),
    }
}

fn event_changes(l: Lang, d: &SnapshotDiff) -> Vec<Change> {
    let mut rows = Vec::new();
    if d.old_summary.is_none() || d.new_summary.is_none() {
        return rows;
    }
    for (&key, &delta) in &d.by_category_delta {
        if delta != 0 {
            let lookup = |summary: &diag_model::EventSummaryCounts| {
                summary.by_category.get(&key).copied().unwrap_or(0)
            };
            rows.push(count(
                l,
                category(l, key),
                delta,
                d.old_summary.as_ref().map(lookup),
                d.new_summary.as_ref().map(lookup),
            ));
        }
    }
    if d.normal_shutdown_delta != 0 {
        rows.push(count(
            l,
            l.t("正常關機", "Normal shutdowns"),
            d.normal_shutdown_delta,
            d.old_summary.as_ref().map(|s| s.normal_shutdown_count),
            d.new_summary.as_ref().map(|s| s.normal_shutdown_count),
        ));
    }
    rows
}

#[test]
fn recent_pair_orders_older_first_and_skips_recordings() {
    let files = [
        "session-4.json",
        "snapshot-3.json",
        "session-2.json",
        "snapshot-1.json",
    ]
    .map(PathBuf::from);
    assert!(recent_pair(&files[..3]).is_none());
    assert_eq!(
        recent_pair(&files),
        Some([Some(files[3].clone()), Some(files[1].clone())])
    );
}

#[test]
fn an_absent_baseline_cannot_yield_an_event_delta() {
    let mut base = SystemSnapshot::new(std::time::SystemTime::now().into(), 7, None);
    let mut current = base.clone();
    let mut report = diag_model::EventsReport::default();
    report.summary.normal_shutdown_count = 2;
    current.events = Some(report);
    assert!(event_changes(Lang::En, &SnapshotDiff::between(&base, &current)).is_empty());
    base.events = Some(Default::default());
    assert_eq!(
        event_changes(Lang::En, &SnapshotDiff::between(&base, &current)).len(),
        1
    );
}

fn hardware(module: &str, h: &HardwareChange) -> Change {
    Change {
        category: module.into(),
        target: h.target.clone(),
        field: h.field.clone(),
        old: (!h.old.is_null()).then(|| {
            h.old
                .as_str()
                .map_or_else(|| h.old.to_string(), String::from)
        }),
        new: (!h.new.is_null()).then(|| {
            h.new
                .as_str()
                .map_or_else(|| h.new.to_string(), String::from)
        }),
    }
}

fn changes(ui: &mut Ui, l: Lang, d: &SnapshotDiff, view: &mut Diff) {
    let selected = &mut view.selected;
    let module = &mut view.module;
    let groups = [
        (l.t("事件", "Events"), &d.event_changes),
        (l.t("儲存", "Storage"), &d.storage_changes),
        ("GPU", &d.gpu_changes),
        (l.t("螢幕", "Display"), &d.display_changes),
        (l.t("平台", "Platform"), &d.platform_changes),
        (l.t("裝置與驅動", "Devices & drivers"), &d.devices_changes),
        (l.t("硬體監控", "Sensors"), &d.sensor_changes),
        (
            l.t("CPU 縮缸檢測", "CPU diagnostics"),
            &d.cpu_degradation_changes,
        ),
        ("Vanguard", &d.valorant_changes),
        (l.t("時間軸", "Timeline"), &d.timeline_changes),
        (l.t("錄製", "Session"), &d.session_changes),
        (l.t("關聯", "Bindings"), &d.correlation_changes),
    ];
    let mut counts = event_changes(l, d);
    let mut incidents = if d.old_summary.is_some() && d.new_summary.is_some() {
        d.new_incidents.as_slice()
    } else {
        &[]
    };
    let available = groups
        .iter()
        .enumerate()
        .map(|(idx, (_, group))| {
            group.as_ref().map_or(0, Vec::len)
                + if idx == 0 {
                    counts.len() + incidents.len()
                } else {
                    0
                }
        })
        .collect::<Vec<_>>();
    let prev = *module;
    if module.is_some_and(|n| available.get(n).is_none_or(|v| *v == 0)) {
        *module = None;
    }
    if d.old_summary.is_some() != d.new_summary.is_some() {
        theme::notice(
            ui,
            AMBER,
            l.t(
                "其中一份快照缺少事件資料，已略過事故次數及新增事件比較。",
                "One snapshot has no event report. Incident counts and new events are excluded.",
            ),
        );
    }
    if available.iter().filter(|n| **n > 0).count() > 1 {
        ui.horizontal(|ui| {
            theme::label(ui, l.t("篩選模組", "Filter module"));
            let all = l.t("全部模組", "All modules");
            egui::ComboBox::from_id_salt("diff.module")
                .width(246.)
                .selected_text(module.map_or(all, |n| groups[n].0))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        module,
                        None,
                        format!("{all}  ·  {}", available.iter().sum::<usize>()),
                    );
                    for (n, (name, _)) in groups.iter().enumerate() {
                        if available[n] > 0 {
                            ui.selectable_value(
                                module,
                                Some(n),
                                format!("{name}  ·  {}", available[n]),
                            );
                        }
                    }
                });
        });
    } else {
        *module = None;
    }
    if *module != prev {
        *selected = None;
    }
    if module.is_some_and(|i| i != 0) {
        counts.clear();
        incidents = &[];
    }
    let groups: Vec<_> = groups
        .into_iter()
        .enumerate()
        .filter_map(|(i, v)| module.is_none_or(|n| i == n).then_some(v))
        .collect();
    let unfiltered = counts.len()
        + incidents.len()
        + groups
            .iter()
            .filter_map(|(_, changes)| changes.as_ref().map(Vec::len))
            .sum::<usize>();
    let mut reset = *module != prev || view.last_language != Some(l);
    view.last_language = Some(l);
    ui.horizontal_wrapped(|ui| {
        theme::label(ui, l.t("搜尋變更", "Find changes"));
        reset |= view.search.show(
            ui,
            Page::Diff,
            l,
            l.t(
                "模組、項目、欄位或事件碼   Ctrl+F",
                "Module, target, field or code   Ctrl+F",
            ),
            (ui.available_width() - 65.).clamp(135., 335.),
        );
    });
    if reset {
        *selected = None;
        view.previews.clear();
        view.detail = None;
        view.matching.clear();
        let tokens = view.search.tokens();
        if !tokens.empty() {
            let labels = counts.iter().map(|c| (&c.category, &c.target, &c.field));
            for (i, (a, b, c)) in labels.enumerate() {
                if tokens.matches(None, || format!("{a} {b} {c}")) {
                    view.matching.push(i);
                }
            }
            for (i, event) in incidents.iter().enumerate() {
                if tokens.matches(None, || {
                    format!(
                        "Events 事件 {} {} {} {}",
                        category(l, event.category),
                        event.primary_code,
                        event.id,
                        event.device_or_file.as_deref().unwrap_or_default()
                    )
                }) {
                    view.matching.push(counts.len() + i);
                }
            }
            let mut idx = counts.len() + incidents.len();
            for (label, records) in &groups {
                for row in records.iter().flatten() {
                    if tokens.matches(None, || {
                        let field = if row.old.is_object() || row.old.is_array() {
                            preview::row(label, row).field
                        } else {
                            row.field.clone()
                        };
                        format!("{label} {} {field}", row.target)
                    }) {
                        view.matching.push(idx);
                    }
                    idx += 1;
                }
            }
        }
    }
    let filtered = !view.search.text.trim().is_empty();
    let total = if filtered {
        view.matching.len()
    } else {
        unfiltered
    };
    // Materialize only visible values. A single change may contain entire
    // SMART maps, so avoid formatting every old/new value on each repaint.
    let clock = crate::clock::get(ui);
    let at =
        |index: usize, preview_cache: Option<&mut BTreeMap<usize, Change>>| -> Option<Change> {
            let display_index = index;
            let index = if filtered {
                *view.matching.get(index)?
            } else {
                index
            };
            if let Some(c) = counts.get(index) {
                return Some(c.clone());
            }
            let mut i = index - counts.len();
            if let Some(r) = incidents.get(i) {
                return Some(Change {
                    category: if d
                        .event_scope
                        .as_ref()
                        .is_some_and(|scope| r.timestamp_utc <= scope.old_capture_utc)
                    {
                        l.t("既有", "Historical")
                    } else {
                        l.t("事件", "Events")
                    }
                    .into(),
                    target: clock.tagged(r.timestamp_utc, "%Y-%m-%d %H:%M:%S"),
                    field: category(l, r.category).into(),
                    old: None,
                    new: Some(r.primary_code.clone()),
                });
            }
            i -= incidents.len();
            for (name, records) in &groups {
                if let Some(items) = records {
                    if let Some(h) = items.get(i) {
                        return Some(if let Some(cache) = preview_cache {
                            cache
                                .entry(display_index)
                                .or_insert_with(|| preview::row(name, h))
                                .clone()
                        } else {
                            hardware(name, h)
                        });
                    }
                    i -= items.len();
                }
            }
            None
        };
    theme::group_gap(ui);
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            section(ui, l.t("變更記錄", "Changes"));
            theme::mono(
                ui,
                &if filtered {
                    format!("{total} / {unfiltered}")
                } else {
                    total.to_string()
                },
            );
        });
        if total == 0 {
            if filtered && unfiltered > 0 {
                theme::label(ui, l.t("沒有相符變更", "No matching changes"));
            } else if groups.iter().any(|(_, g)| g.is_some())
                || d.old_summary.is_some() && d.new_summary.is_some()
            {
                theme::label(ui, l.t("共同模組沒有變更", "No changes in shared modules"));
            } else {
                theme::label(ui, l.t("沒有共同模組", "No shared modules"));
            }
            return;
        }
        const WIDTHS: [f32; 5] = [12., 22., 24., 21., 21.];
        line(
            ui,
            WIDTHS,
            [
                Cell::new(l.t("模組", "Module")),
                Cell::new(l.t("項目", "Target")),
                Cell::new(l.t("欄位", "Field")),
                Cell::number(l.t("原值 A", "Before A")),
                Cell::number(l.t("新值 B", "After B")),
            ],
            29.,
            Row::Header,
        );
        let mut scroll = ScrollArea::vertical()
            .id_salt(("changes", *module))
            .max_height(355.)
            .auto_shrink([false, true]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show_rows(ui, 26., total, |ui, range| {
            view.previews.retain(|i, _| range.contains(i));
            for i in range {
                let Some(c) = at(i, Some(&mut view.previews)) else {
                    continue;
                };
                let active = *selected == Some(i);
                let old_col = if c.new.is_none() { RED } else { MUTED };
                let new_col = if c.old.is_none() { GREEN } else { BLUE };
                if line(
                    ui,
                    WIDTHS,
                    [
                        Cell::new(c.category),
                        Cell::code(c.target),
                        Cell::code(c.field),
                        Cell::number(c.old.as_deref().unwrap_or(NA)).tint(old_col),
                        Cell::number(c.new.as_deref().unwrap_or(NA)).tint(new_col),
                    ],
                    26.,
                    if active { Row::Selected } else { Row::Link },
                )
                .clicked()
                {
                    *selected = (!active).then_some(i);
                }
            }
        });
    });
    // Format the full original values once for the selected row, keeping
    // copy independent of the table's abbreviated, potentially elided cells.
    if let Some(i) = *selected {
        if view
            .detail
            .as_ref()
            .is_none_or(|(n, local, _)| *n != i || *local != clock.0)
        {
            view.detail = at(i, None).map(|c| (i, clock.0, c));
        }
    } else {
        view.detail = None;
    }
    if let Some((_, _, c)) = &view.detail {
        theme::group_gap(ui);
        theme::section().show(ui, |ui| {
            ui.set_width(ui.available_width());
            section(ui, &format!("{}    ·    {}", c.target, c.field));
            ui.columns(2, |cols| {
                for (col, (key, v)) in cols.iter_mut().zip([("A", &c.old), ("B", &c.new)]) {
                    let val = v.as_deref().unwrap_or(NA);
                    col.horizontal(|ui| {
                        theme::mono(ui, key);
                        copy(ui, l, val);
                    });
                    col.add(
                        egui::Label::new(RichText::new(val).monospace())
                            .wrap()
                            .selectable(true),
                    );
                }
            });
        });
    }
}
