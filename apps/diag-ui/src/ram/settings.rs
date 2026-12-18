use super::*;
use std::path::PathBuf;

const CHECKPOINT: &str = "data/ram/checkpoint.json";
fn suite(l: Lang, preset: &Suite) -> &'static str {
    match preset {
        Suite::Quick => l.t("快速 · Quick", "Quick"),
        Suite::Standard => l.t("標準 · V12 + tRDWR", "Standard · V12 + tRDWR"),
        Suite::Extended => l.t("深度 · Pro", "Extended · Pro"),
        Suite::Custom { .. } => l.t("自訂項目", "Custom"),
    }
}

fn choose(ui: &mut Ui, l: Lang, c: &mut Config) {
    theme::label(ui, l.t("測試方案", "Test suite"));
    egui::ComboBox::from_id_salt("ram.suite")
        .width(ui.available_width())
        .selected_text(suite(l, &c.suite))
        .show_ui(ui, |ui| {
            let custom = Suite::Custom {
                enabled_patterns: c.patterns(),
            };
            for mode in [Suite::Quick, Suite::Standard, Suite::Extended, custom] {
                let chosen = std::mem::discriminant(&mode) == std::mem::discriminant(&c.suite);
                if ui.selectable_label(chosen, suite(l, &mode)).clicked() {
                    if !matches!(mode, Suite::Custom { .. }) {
                        c.enable_row_hammer = false;
                    }
                    c.suite = mode;
                }
            }
        });
}

fn schedule_selector(ui: &mut Ui, l: Lang, c: &mut Config) {
    theme::label(ui, l.t("執行緒排程", "Worker scheduling"));
    ui.horizontal(|ui| {
        let count = match c.scheduling {
            Scheduling::CustomCount(n) => n,
            _ => 1,
        };
        let space = if matches!(c.scheduling, Scheduling::CustomCount(_)) {
            79.
        } else {
            0.
        };
        egui::ComboBox::from_id_salt("ram.schedule")
            .width((ui.available_width() - space).max(88.))
            .selected_text(schedule(l, c.scheduling))
            .show_ui(ui, |ui| {
                for mode in [
                    Scheduling::AllCores,
                    Scheduling::PCoresOnly,
                    Scheduling::CustomCount(count),
                ] {
                    ui.selectable_value(&mut c.scheduling, mode, schedule(l, mode));
                }
            });
        if let Scheduling::CustomCount(n) = &mut c.scheduling {
            ui.add(egui::DragValue::new(n).range(1..=u32::MAX).suffix(" T"));
        }
    });
}
fn cache_selector(ui: &mut Ui, l: Lang, c: &mut Config) {
    theme::label(ui, l.t("快取繞過", "Cache bypass"));
    egui::ComboBox::from_id_salt("ram.cache")
        .width(ui.available_width())
        .selected_text(RichText::new(cache(l, c.cache_bypass_mode)).color(
            if c.cache_bypass_mode == Cache::Off {
                AMBER
            } else {
                TEXT
            },
        ))
        .show_ui(ui, |ui| {
            for mode in [Cache::Auto, Cache::FlushAll, Cache::Off] {
                ui.selectable_value(&mut c.cache_bypass_mode, mode, cache(l, mode));
            }
        });
}

fn request(ui: &mut Ui, l: Lang, c: &mut Config) {
    theme::label(ui, l.t("測試容量", "Requested memory"));
    ui.horizontal(|ui| {
        let mut auto = c.requested_mib.is_none();
        if ui.checkbox(&mut auto, l.t("自動", "Auto")).changed() {
            c.requested_mib = (!auto).then_some(1024);
        }
        if let Some(mib) = &mut c.requested_mib {
            ui.add(
                egui::DragValue::new(mib)
                    .range(1..=u32::MAX as u64)
                    .suffix(" MiB"),
            );
        } else {
            ui.label(mono(l.t("安全上限", "Safe maximum"), BLUE));
        }
    });
}

fn passes(ui: &mut Ui, l: Lang, c: &mut Config) {
    theme::label(ui, l.t("輪次 · 1–999", "Passes · 1–999"));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        ui.spacing_mut().button_padding.x = 6.;
        ui.add(egui::DragValue::new(&mut c.passes).range(1..=999));
        for passes in [1, 3, 5, 10, 20] {
            ui.selectable_value(&mut c.passes, passes, passes.to_string());
        }
    });
}

fn limits(ui: &mut Ui, l: Lang, c: &mut Config) {
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(
            &mut c.try_large_pages,
            l.t("嘗試 2 MiB 大頁面", "Try 2 MiB large pages"),
        )
        .on_hover_text(l.t(
            "權限或資源不足時使用 4 KiB 標準頁面",
            "Falls back to 4 KiB pages if privileges or resources are unavailable",
        ));
        ui.add_space(12.);
        let mut checkpoint = c.checkpoint_path.is_some();
        if ui
            .checkbox(&mut checkpoint, l.t("增量 Checkpoint", "Checkpoint"))
            .on_hover_text(CHECKPOINT)
            .changed()
        {
            c.checkpoint_path = checkpoint.then(|| PathBuf::from(CHECKPOINT));
        }
        if c.patterns().contains(&Pattern::BitFade) {
            ui.add_space(10.);
            theme::label(ui, l.t("BitFade 靜置", "BitFade wait"));
            ui.add(
                egui::DragValue::new(&mut c.bit_fade_wait_secs)
                    .range(0..=86400)
                    .suffix(" s"),
            );
        }
    });
    ui.collapsing(l.t("監控與停止條件","Monitoring and stop conditions"),|ui|{
        ui.horizontal_wrapped(|ui|{
            theme::label(ui,l.t("溫度告警","Temperature warning"));
            ui.add(egui::DragValue::new(&mut c.thermal_warn_c).range(5.0..=150.0).suffix(" °C"));
            theme::label(ui,l.t("停止錯誤數","Stop after"));
            ui.add(egui::DragValue::new(&mut c.max_error_count).range(1..=u64::MAX));
        });
        theme::label(ui,l.t("每 500 ms 核對記憶體壓力。可用實體記憶體低於 1024 MiB 時停止。溫度警告另行記錄。","Memory pressure is checked every 500 ms. Testing stops below 1024 MiB available. Thermal warnings are separate."));
    });
}

fn edit(c: &mut Config, pattern: Pattern, selected: bool) {
    let mut enabled_patterns = c.patterns();
    enabled_patterns.retain(|&item| item != pattern);
    if selected {
        enabled_patterns.push(pattern);
    }
    enabled_patterns.sort_unstable();
    c.enable_row_hammer = enabled_patterns.contains(&Pattern::RowHammerBestEffort);
    c.suite = Suite::Custom { enabled_patterns };
}

fn description(l: Lang, id: Pattern) -> &'static str {
    use Pattern::*;
    match id {
        AddressInAddress => l.t("位址樣式", "Address pattern"),
        WalkingOnesZeros => l.t("逐位元移動 1 與 0", "Walking ones and zeros"),
        InverseCheckerboard => l.t("交錯棋盤格反相", "Inverse checkerboard"),
        RandomBlockMove => l.t("隨機區塊搬移", "Random block move"),
        Xorshift64Prng => l.t("固定種子偽隨機序列", "Seeded pseudorandom sequence"),
        RandomSeq64 => l.t("64 位元序列", "64-bit sequence"),
        RandomSeq128 => l.t("128 位元序列", "128-bit sequence"),
        Modulo20 => l.t("模 20 鄰近資料干擾", "Modulo-20 interference"),
        BitFade => l.t("寫入後靜置回讀", "Retention after an idle interval"),
        ByteEnableMask => l.t("局部寫入和保留位元組", "Partial writes and preserved bytes"),
        CacheCoherencyContention => l.t(
            "刻意保留快取以測試一致性",
            "Kept cached by design to exercise coherency",
        ),
        RandomBankConflict => l.t(
            "非連續虛擬位址置換",
            "Non-sequential virtual address permutation",
        ),
        UnalignedStraddling => l.t("跨快取線存取", "Unaligned accesses straddling a cache line"),
        ReadWriteTurnaround => l.t(
            "讀寫交替 · tWTR / tRDWR",
            "Read/write turnaround · tWTR / tRDWR",
        ),
        RowHammerBestEffort => "Best-effort virtual-address simulation (non-bare-metal)",
    }
}

fn pattern_matrix(ui: &mut Ui, l: Lang, c: &mut Config) {
    let selected = c.patterns();
    ui.horizontal_wrapped(|ui| {
        heading(ui, l.t("測試項目", "Test patterns"));
        let tint = if selected.is_empty() { AMBER } else { BLUE };
        theme::badge(ui, &format!("{} / 15", selected.len()), tint);
        if selected.is_empty() {
            ui.colored_label(AMBER, l.t("請最少選一項", "Select at least one pattern"));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.small_button(l.t("清除", "Clear")).clicked() {
                c.enable_row_hammer = false;
                c.suite = Suite::Custom {
                    enabled_patterns: Vec::new(),
                };
            }
            if ui
                .small_button(l.t("選取常規 14 項", "Select 14 patterns"))
                .clicked()
            {
                c.enable_row_hammer = false;
                c.suite = Suite::Extended;
            }
        });
    });
    let cols = if ui.available_width() < 760. { 2 } else { 3 };
    let gap = 8.;
    let width = (ui.available_width() - gap * (cols - 1) as f32) / cols as f32;
    for (row, chunk) in Pattern::ALL.chunks(cols).enumerate() {
        let (_, line) = ui.allocate_space(vec2(ui.available_width(), 36.));
        for (col, &id) in chunk.iter().enumerate() {
            let n = row * cols + col + 1;
            let active = selected.contains(&id);
            let rect = Rect::from_min_size(
                line.min + vec2((width + gap) * col as f32, 0.),
                vec2(width, line.height()),
            );
            let response = ui.interact(rect, ui.id().with(("pattern", id)), Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Checkbox,
                    ui.is_enabled(),
                    active,
                    id.as_str(),
                )
            });
            let hover = response.hovered() || response.has_focus();
            let hammer = id == Pattern::RowHammerBestEffort;
            let tint = if hammer { AMBER } else { BLUE };
            let p = ui.painter_at(rect);
            p.rect_filled(
                rect,
                6.,
                if hover {
                    HOVER
                } else if active {
                    tint.gamma_multiply(0.08)
                } else {
                    CONTROL
                },
            );
            p.rect_stroke(
                rect,
                6.,
                (
                    1.,
                    if hover {
                        tint
                    } else if active {
                        tint.gamma_multiply(0.4)
                    } else {
                        BORDER
                    },
                ),
                StrokeKind::Inside,
            );
            let x = rect.left() + 18.;
            let y = rect.center().y;
            let mark = Rect::from_center_size(pos2(x, y), vec2(15., 15.));
            if active {
                p.rect_filled(mark, 3., tint);
                p.line_segment([pos2(x - 4., y), pos2(x - 1., y + 3.)], (1.8, theme::BG));
                p.line_segment(
                    [pos2(x - 1., y + 3.), pos2(x + 4., y - 3.)],
                    (1.8, theme::BG),
                );
            } else {
                p.rect_stroke(
                    mark,
                    3.,
                    (1., if hammer { AMBER } else { MUTED }),
                    StrokeKind::Inside,
                );
            }
            p.text(
                pos2(x + 16., y),
                Align2::LEFT_CENTER,
                format!("{n:02}"),
                FontId::monospace(12.),
                if active { tint } else { MUTED },
            );
            let label = if hammer {
                l.t("Row Hammer 模擬", "Row Hammer simulation")
            } else {
                id.as_str()
            };
            p.text(
                pos2(x + 39., y),
                Align2::LEFT_CENTER,
                label,
                FontId::monospace(12.4),
                if hammer {
                    AMBER
                } else if active {
                    TEXT
                } else {
                    MUTED
                },
            );
            if response.clicked() {
                edit(c, id, !active);
            }
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("{}\n{}", id.as_str(), description(l, id)));
        }
    }
    if c.enable_row_hammer {
        ui.horizontal_wrapped(|ui| {
            theme::badge(ui, l.t("Row Hammer 模擬", "Row Hammer simulation"), AMBER);
            ui.colored_label(AMBER, description(l, Pattern::RowHammerBestEffort));
        });
    }
}

pub(super) fn show(ui: &mut Ui, l: Lang, c: &mut Config, installed: Option<u64>) {
    card(ui, |ui| {
        ui.horizontal(|ui| {
            heading(ui, l.t("測試設定", "Test configuration"));
            if let Some(mib) = installed {
                theme::badge(
                    ui,
                    &format!("{:.1} GiB  ·  SMBIOS", mib as f64 / 1024.),
                    MUTED,
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                theme::label(
                    ui,
                    l.t(
                        "最多使用可用記憶體的 80% · 保留 2048 MiB",
                        "Up to 80% of available memory · 2048 MiB reserve",
                    ),
                );
            });
        });
        ui.columns(2, |cols| {
            choose(&mut cols[0], l, c);
            passes(&mut cols[1], l, c);
        });
        ui.columns(3, |cols| {
            request(&mut cols[0], l, c);
            schedule_selector(&mut cols[1], l, c);
            cache_selector(&mut cols[2], l, c);
        });
        limits(ui, l, c);
        if c.cache_bypass_mode == Cache::Off {
            ui.colored_label(
                AMBER,
                l.t(
                    "快取繞過已停用 · 對照模式",
                    "Cache bypass disabled · Control run",
                ),
            );
        }
    });
    card(ui, |ui| pattern_matrix(ui, l, c));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editing_presets_makes_row_hammer_explicit_and_never_implicit() {
        let mut config = Config::default();
        edit(&mut config, Pattern::BitFade, true);
        assert!(matches!(config.suite, Suite::Custom { .. }));
        assert_eq!(config.patterns().len(), 11);
        assert!(!config.enable_row_hammer);
        edit(&mut config, Pattern::RowHammerBestEffort, true);
        assert!(config.enable_row_hammer);
        assert!(config.validate().is_ok());
        edit(&mut config, Pattern::RowHammerBestEffort, false);
        assert!(!config.enable_row_hammer);
        assert!(!config.patterns().contains(&Pattern::RowHammerBestEffort));
    }
}
