use super::*;
use ThreadAllocation::{CoreRatio, FixedThreads};

fn toggle(c: &mut Config, map: &Map, id: usize) {
    let mut next = c
        .selected(map)
        .into_iter()
        .map(|x| x.core_index)
        .collect::<Vec<_>>();
    if next.contains(&id) {
        next.retain(|v| *v != id)
    } else {
        next.push(id)
    }
    next.sort_unstable();
    c.core_selection = Selection::CustomCores;
    c.selected_core_indices = next;
}

fn cores(ui: &mut Ui, map: &Map, c: &mut Config, l: Lang) {
    let favored = map.cores.iter().any(|v| v.is_favored && v.is_p_core);
    ui.horizontal_wrapped(|ui| {
        title(ui, l.t("物理核心", "Physical cores"));
        ui.add_space(6.);
        for (selection, text, available) in [
            (
                Selection::FavoredPCoresOnly,
                l.t("僅特挑 P-Core", "Favored P"),
                favored,
            ),
            (Selection::AllPCores, "P-Core", map.p_core_count != 0),
            (Selection::AllECores, "E-Core", map.e_core_count != 0),
            (Selection::AllMixed, l.t("P + E 全選", "All P + E"), true),
        ] {
            let res = ui
                .add_enabled_ui(available, |ui| {
                    theme::tab(ui, c.core_selection == selection, text)
                })
                .inner;
            if res.clicked() {
                c.core_selection = selection;
                c.selected_core_indices.clear();
            }
            if !available {
                res.on_disabled_hover_text(
                    l.t("此拓撲沒有可確認的對應核心", "No verified matching cores"),
                );
            }
        }
        let n = c.selected(map).len();
        ui.add_space(6.);
        let caption = if n == 0 {
            l.t("未選核心", "No cores selected").into()
        } else {
            format!("{}  {n} / {}", l.t("已選", "Selected"), map.cores.len())
        };
        ui.label(mono(caption, if n == 0 { AMBER } else { MUTED }));
    });

    theme::divider(ui);
    let target = if ui.available_width() >= 920. { 12 } else { 8 };
    let row_size = if map.cores.len() <= target {
        map.cores.len().max(1)
    } else {
        target
    };
    let gap = 5.;
    let cell = ((ui.available_width() + gap) / row_size as f32 - gap).min(114.);
    let selected = c
        .selected(map)
        .iter()
        .map(|core| core.core_index)
        .collect::<Vec<_>>();
    for row in map.cores.chunks(row_size) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for core in row {
                let id = core.core_index;
                let enabled = selected.contains(&id);
                let (r, response) = ui.allocate_exact_size(vec2(cell, 28.), Sense::click());
                if response.clicked() {
                    toggle(c, map, id);
                }
                let p = ui.painter();
                let active = enabled || response.hovered() || response.has_focus();
                if response.hovered() || response.has_focus() {
                    p.rect_filled(r, theme::RADIUS_CONTROL, theme::BG_SUBTLE);
                }
                let offset = vec2((0.5 * cell - 8.).min(22.), 0.);
                if enabled {
                    theme::glyph(
                        p,
                        Rect::from_center_size(r.center() - offset, vec2(13., 13.)),
                        theme::Glyph::Check,
                        MUTED,
                    );
                }
                let text = label(map, core);
                p.text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    &text,
                    FontId::monospace(theme::DATA_SIZE),
                    if active { TEXT } else { MUTED },
                );
                if core.is_favored {
                    star(ui, r.center() + offset, 6.);
                }
                response.on_hover_text(format!(
                    "{text}   ·   {} #{id}   ·   APIC {}\nGroup {}   ·   LP {:?}\nEfficiency {}   ·   Scheduling {}",
                    l.t("物理核心", "Physical core"),
                    apic(&core.apic_ids),
                    core.group,
                    core.logical_processor_ids,
                    core.efficiency_class,
                    core.scheduling_class,
                ));
            }
        });
    }
}

fn choose(c: &mut Config, p: Preset) {
    if p == Preset::Custom {
        c.preset = p;
        return;
    }
    let mut next = p.to_config();
    next.core_selection = c.core_selection;
    next.selected_core_indices
        .clone_from(&c.selected_core_indices);
    next.failure_policy = c.failure_policy;
    next.pkg_temp_limit_c = c.pkg_temp_limit_c;
    *c = next;
}

fn profile(ui: &mut Ui, c: &mut Config, folded: &mut bool, previous: &mut Option<u32>, l: Lang) {
    ui.horizontal_wrapped(|ui| {
        title(ui, l.t("檢測方案", "Profile"));
        ui.add_space(6.);
        for (preset, text) in [
            (Preset::Quick, l.t("快速快篩 · 2 輪", "Quick · 2")),
            (Preset::Standard, l.t("標準排查 · 4 輪", "Standard · 4")),
            (Preset::Deep, l.t("深度驗證 · 8 輪", "Deep · 8")),
            (Preset::Custom, l.t("自訂參數", "Custom")),
        ] {
            if theme::tab(ui, c.preset == preset, text).clicked() {
                choose(c, preset);
                if preset == Preset::Custom {
                    *folded = false
                }
            }
        }
        ui.add_space(5.);
        let text = if *folded {
            l.t("展開設定", "Show stages")
        } else {
            l.t("摺疊設定", "Hide stages")
        };
        if ui.button(text).clicked() {
            *folded = !*folded;
        }
    });
    theme::divider(ui);
    ui.horizontal_wrapped(|ui| {
        theme::label(ui, l.t("輪次", "Loops"));
        ui.add_enabled_ui(c.loops.is_some(), |ui| {
            let mut n = c.loops.or(*previous).unwrap_or(1);
            if ui.add(egui::DragValue::new(&mut n).range(1..=50)).changed() {
                c.loops = Some(n);
                c.preset = Preset::Custom;
            }
        });
        let mut infinite = c.loops.is_none();
        if ui
            .checkbox(&mut infinite, l.t("持續循環", "Continuous"))
            .changed()
        {
            if infinite {
                *previous = c.loops.take();
            } else {
                c.loops = Some(previous.unwrap_or(1));
            }
            c.preset = Preset::Custom;
        }
        ui.add_space(8.);
        theme::label(ui, l.t("出錯策略", "On error"));
        theme::tab_value(
            ui,
            &mut c.failure_policy,
            FailurePolicy::StopOnFirstError,
            l.t("首錯即停", "Stop first"),
        );
        theme::tab_value(
            ui,
            &mut c.failure_policy,
            FailurePolicy::CompletePassAndMapCores,
            l.t("完成本輪並映射", "Map this pass"),
        );
        ui.add_space(8.);
        theme::label(ui, l.t("溫度上限", "Cutoff"));
        ui.add(
            egui::DragValue::new(&mut c.pkg_temp_limit_c)
                .range(1..=100)
                .suffix(" °C"),
        )
        .on_hover_text(l.t(
            "只適用於可讀取的 CPU 封裝溫度",
            "Only applies to measured CPU package temperature",
        ));
    });
}

fn allocation(ui: &mut Ui, s: &mut WorkloadStageConfig, cap: usize, n: usize, l: Lang) {
    let mut mode = match s.thread_allocation {
        CoreRatio { pct, .. } => pct,
        FixedThreads(_) => 0,
    };
    let name = |v: u8| {
        if v == 0 {
            l.t("指定", "Fixed").to_owned()
        } else {
            format!("{v}%")
        }
    };
    let current = mode;
    egui::ComboBox::from_id_salt("allocation")
        .width(80.)
        .selected_text(name(mode))
        .show_ui(ui, |ui| {
            for v in [25, 50, 75, 100, 0] {
                ui.selectable_value(&mut mode, v, name(v));
            }
        });
    if current != mode {
        s.thread_allocation = if mode == 0 {
            FixedThreads(n.max(1) as u32)
        } else {
            CoreRatio {
                pct: mode,
                min_cores: 1,
                max_cores: u32::MAX,
            }
        };
    }
    match &mut s.thread_allocation {
        FixedThreads(fixed) => {
            // Preserve custom count across changes in selected cores. The
            // effective value to the right is clamped by the engine.
            ui.add(egui::DragValue::new(fixed).range(1..=4096).suffix("T"))
                .on_hover_text(format!("{} {cap}T", l.t("可用", "Available")));
        }
        CoreRatio {
            min_cores,
            max_cores,
            ..
        } => {
            if *max_cores < u32::MAX {
                ui.label(mono(format!("{}–{}", min_cores, max_cores), MUTED))
                    .on_hover_text(l.t("預設最小及最大核心數", "Preset minimum and maximum"));
            }
        }
    }
}

fn pulse_controls(ui: &mut Ui, s: &mut WorkloadStageConfig, l: Lang) {
    let (label, default_active, default_idle, jitter) = match s.kind {
        Kind::JitTlsBurst => (
            l.t("JIT 脈衝", "JIT pulses"),
            25,
            10,
            l.t("隨機抖動 · 5–35 ms", "Jitter · 5–35 ms"),
        ),
        Kind::WindowsSetupSimulation => (
            l.t("部署脈衝", "Setup pulses"),
            35,
            3,
            l.t("隨機抖動 · 1–5 ms", "Jitter · 1–5 ms"),
        ),
        _ => return,
    };
    ui.horizontal_wrapped(|ui| {
        ui.add_sized(vec2(92., 26.), egui::Label::new(mono(label, TEXT)));
        theme::label(ui, l.t("運算", "Active"));
        let mut active = s.pulse_active_ms.unwrap_or(default_active);
        if ui
            .add_sized(
                vec2(84., 26.),
                egui::DragValue::new(&mut active)
                    .range(1..=60000)
                    .suffix(" ms"),
            )
            .changed()
        {
            s.pulse_active_ms = Some(active);
        }
        ui.add_space(6.);
        theme::label(ui, l.t("閒置", "Idle"));
        let mut idle = s.pulse_idle_ms.unwrap_or(default_idle);
        let hint = l.t(
            "啟用抖動時按顯示範圍暫停，關閉後使用固定閒置時間。",
            "Jitter uses the displayed range. Turn it off to use the fixed idle time.",
        );
        ui.add_enabled_ui(!s.pulse_jitter, |ui| {
            if ui
                .add_sized(
                    vec2(84., 26.),
                    egui::DragValue::new(&mut idle)
                        .range(0..=60000)
                        .suffix(" ms"),
                )
                .on_disabled_hover_text(hint)
                .changed()
            {
                s.pulse_idle_ms = Some(idle);
            }
        });
        ui.add_space(6.);
        ui.checkbox(&mut s.pulse_jitter, jitter).on_hover_text(hint);
    });
}

fn stage_table(ui: &mut Ui, c: &mut Config, map: &Map, l: Lang) {
    let chosen = c.selected(map);
    let physical = chosen.len();
    let logical = chosen
        .iter()
        .map(|v| v.logical_processor_ids.len())
        .sum::<usize>();
    let wide = ui.available_width() >= 900.;
    let w = ui.available_width();
    let left = ui.cursor().left();
    let allocate = w * 0.327;
    let actual = allocate + 170.;
    let time = (w * 0.659).max(actual + 60.);
    let smt = w - 119.;
    let full = Kind::ALL
        .iter()
        .all(|kind| c.stages.iter().any(|s| s.kind == *kind));
    let heading = if full {
        l.t("運算項目 · 6 種模擬環境", "Workload · 6 simulations")
    } else {
        l.t("運算項目", "Workload")
    };
    let columns = [
        (8., heading),
        (allocate, l.t("執行緒分配", "Allocation")),
        (actual, l.t("實際", "Actual")),
        (time, l.t("時間", "Duration")),
        (smt, l.t("核心綁定", "Affinity")),
    ];
    let (head, _) = ui.allocate_exact_size(vec2(w, 26.), Sense::hover());
    theme::row(ui, head, false, false);
    for (x, label) in columns {
        ui.painter().text(
            pos2(left + x, head.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(theme::SECTION_SIZE),
            MUTED,
        );
    }
    ui.spacing_mut().item_spacing.y = 0.;
    for s in &mut c.stages {
        let sweep = s.kind == Kind::PerCoreBoostSweep;
        let before = s.clone();
        ui.push_id(("cpu.workload", s.kind), |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(w, 28.), Sense::hover());
            theme::row(ui,r,ui.rect_contains_pointer(r),false);
            let cell = |x: f32, width: f32| {
                Rect::from_min_size(pos2(left + x, r.top() + 1.), vec2(width, theme::ROW_HEIGHT))
            };
            let text = stage_label(l, s.kind);
            let mut name = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(cell(8., allocate - 14.))
                    .layout(Layout::left_to_right(Align::Center))
                    .id_salt("name"),
            );
            let response = name.checkbox(&mut s.enabled, text);
            if s.kind == Kind::WindowsSetupSimulation {
                response.on_hover_text(l.t(
                    "WindowsSetupSimulation · 32 MiB 映像解壓及 Hive / INF 交易。只使用記憶體。",
                    "WindowsSetupSimulation · 32 MiB image decompression and Hive / INF transactions in memory.",
                ));
            }
            let mut sub = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(cell(allocate, actual - allocate - 6.))
                    .layout(Layout::left_to_right(Align::Center))
                    .id_salt("alloc"),
            );
            let n = s.thread_count(physical, logical);
            if sweep {
                sub.label(mono(l.t("逐核 · 1T", "Serial · 1T"), MUTED));
            } else {
                sub.add_enabled_ui(s.enabled, |ui| {
                    allocation(ui, s, if s.allow_smt { logical } else { physical }, n, l)
                });
            }
            let suffix = if sweep {
                l.t(" s / 核", " s / core")
            } else {
                l.t(" s / 輪", " s / pass")
            };
            ui.place(
                cell(time, if wide { 118. } else { 97. }),
                egui::DragValue::new(&mut s.duration_secs)
                    .range(0..=86400)
                    .suffix(suffix),
            );
            if sweep {
                ui.painter().text(
                    pos2(left + smt, r.center().y),
                    Align2::LEFT_CENTER,
                    l.t("1T / 核", "1T / core"),
                    FontId::monospace(theme::DATA_SIZE),
                    MUTED,
                );
            } else {
                let hint = if s.allow_smt {
                    l.t("允許 SMT", "Allow SMT")
                } else {
                    l.t("1T / 核", "1T / core")
                };
                if ui
                    .place(cell(smt, 112.), Button::selectable(s.allow_smt, hint))
                    .on_hover_text(l.t("切換 SMT 分配", "Toggle SMT allocation"))
                    .clicked()
                {
                    s.allow_smt = !s.allow_smt;
                }
            }
            let n = s.thread_count(physical, logical);
            ui.painter().text(
                pos2(left + actual, r.center().y),
                Align2::LEFT_CENTER,
                format!("{n}T"),
                FontId::monospace(theme::DATA_SIZE),
                if n > 0 { TEXT } else { TEXT_MUTED },
            );
        });
        if before != *s {
            c.preset = Preset::Custom;
        }
    }
    let mut first = true;
    for s in c.stages.iter_mut().filter(|s| {
        matches!(s.kind, Kind::JitTlsBurst | Kind::WindowsSetupSimulation) && s.runnable()
    }) {
        if first {
            ui.spacing_mut().item_spacing.y = 5.;
            ui.add_space(10.);
            first = false;
        }
        let before = s.clone();
        ui.push_id(("cpu.pulse", s.kind), |ui| pulse_controls(ui, s, l));
        if before != *s {
            c.preset = Preset::Custom;
        }
    }
}

pub(super) fn show(
    ui: &mut Ui,
    map: &Map,
    c: &mut Config,
    folded: &mut bool,
    previous: &mut Option<u32>,
    l: Lang,
) {
    section(ui, |ui| cores(ui, map, c, l));
    section(ui, |ui| {
        profile(ui, c, folded, previous, l);
        if !*folded {
            stage_table(ui, c, map, l);
        }
        if let Err(err) = c.validate() {
            ui.horizontal_wrapped(|ui| {
                let mark = ui.allocate_space(vec2(10., 18.)).1;
                ui.painter().circle_filled(mark.center(), 3., AMBER);
                ui.label(mono(err.to_string(), TEXT));
            });
        }
    });
}
