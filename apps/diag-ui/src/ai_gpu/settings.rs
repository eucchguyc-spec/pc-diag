use super::*;
use diag_model::AiGpuTripAction as ActionOnTrip;
use egui::{DragValue, Slider};

pub(super) fn show(ui: &mut Ui, s: &mut State) {
    let l = s.lang;
    if adapters(ui, l, &mut s.ai_gpu) {
        s.send(Action::ProbeAiGpu);
    }
    let panel = &mut s.ai_gpu;
    if panel.inventory.is_empty() || panel.probe.is_some() || panel.probe_error.is_some() {
        return;
    }
    ui.add_space(5.);
    let cfg = &mut panel.config;
    let old = cfg.clone();
    ui.horizontal_wrapped(|ui| {
        theme::section_label(ui, l.t("測試模式", "Mode"));
        for mode in [
            Mode::SingleOrIndependent,
            Mode::MultiGpuPipeline,
            Mode::MultiGpuSyncBurst,
            Mode::PcieMatrixOnly,
        ] {
            theme::tab_value(ui, &mut cfg.mode, mode, mode_name(l, mode));
        }
    });
    if panel.selected.is_empty() {
        theme::label(
            ui,
            l.t(
                "請勾選顯卡。核顯預設關閉。",
                "Select a GPU. Integrated GPUs are off by default.",
            ),
        );
    } else if multi(cfg.mode) && panel.selected.len() < 2 {
        theme::label(
            ui,
            l.t(
                "此模式需要至少兩張顯卡。",
                "This mode requires at least two GPUs.",
            ),
        );
    } else if cfg.mode == Mode::MultiGpuSyncBurst {
        theme::notice(
            ui,
            AMBER,
            l.t(
                "同步爆發可能造成瞬間高功耗。軟件取樣無法防止電源過流跳脫。",
                "Simultaneous bursts may cause power spikes faster than software monitoring can respond.",
            ),
        );
    }
    if cfg.mode == Mode::PcieMatrixOnly {
        ui.horizontal_wrapped(|ui| {
            theme::label(ui, l.t("單次傳輸", "Transfer"));
            ui.add(
                DragValue::new(&mut cfg.size_mb)
                    .range(1..=256)
                    .suffix(" MiB"),
            );
            theme::label(
                ui,
                l.t(
                    "暖身 1 次 · 3 次中位數 · 雙向測量",
                    "1 warmup · median of 3 · both directions",
                ),
            );
        });
    } else {
        workload(ui, l, cfg);
    }
    limits(ui, l, cfg);
    panel.dirty |= old != *cfg;
    for device in panel
        .inventory
        .iter()
        .filter(|d| panel.selected.contains(&d.luid))
    {
        let t = &device.initial.telemetry;
        let mut missing = Vec::new();
        if cfg.core_enabled && t.core_temp_c.is_none() {
            missing.push(l.t("核心溫度", "Core temperature"));
        }
        if cfg.vram_enabled && t.hotspot_temp_c.is_none() && t.memory_junction_temp_c.is_none() {
            missing.push("VRAM / Hotspot");
        }
        if (cfg.per_gpu_enabled || cfg.total_enabled) && t.power_watts.is_none() {
            missing.push(l.t("功耗", "Power"));
        }
        if !missing.is_empty() {
            theme::label(
                ui,
                &format!(
                    "GPU #{}  ·  {}  ·  {}",
                    device.gpu_index,
                    missing.join(", "),
                    l.t(
                        "不支援此感測器或未取得讀數，缺值時無法熔斷",
                        "Sensor unavailable or unsupported. No trip on missing readings."
                    )
                ),
            );
        }
    }
}

fn adapters(ui: &mut Ui, l: Lang, p: &mut Panel) -> bool {
    let mut refresh = false;
    ui.horizontal(|ui| {
        theme::section_label(ui, l.t("參與顯卡", "GPUs"));
        if p.probe.is_some() {
            ui.spinner();
            theme::label(ui, l.t("正在辨識 DX12 顯卡", "Detecting DX12 adapters"));
            return;
        }
        if !p.inventory.is_empty() && p.probe_error.is_none() {
            theme::mono(ui, &format!("{}/{}", p.selected.len(), p.inventory.len()));
            if ui.small_button(l.t("全選", "All")).clicked() {
                p.selected = p.inventory.iter().map(|d| d.luid.clone()).collect();
            }
            if ui.small_button(l.t("清除", "None")).clicked() {
                p.selected.clear();
            }
        }
        refresh = ui.small_button(l.t("更新清單", "Refresh list")).clicked();
    });
    if p.probe.is_some() {
        return false;
    }
    if let Some(err) = &p.probe_error {
        theme::notice(ui, RED, err);
    } else if p.loaded && p.inventory.is_empty() {
        theme::label(
            ui,
            l.t(
                "未偵測到可用的 DX12 顯卡",
                "No compatible DX12 GPUs detected",
            ),
        );
    } else {
        for d in &p.inventory {
            let mut checked = p.selected.contains(&d.luid);
            let label = format!(
                "GPU #{}  ·  {}  ·  {} MiB  ·  PCIe {}  ·  {}{}",
                d.gpu_index,
                adapter_name(d),
                d.vram_mib,
                link(&d.initial.link),
                precision(l, d),
                if d.discrete {
                    ""
                } else {
                    l.t("  ·  核顯", "  ·  Integrated")
                }
            );
            let response = ui.checkbox(&mut checked, label).on_hover_text(format!(
                "{}\nLUID {}  ·  PCI {}  ·  {:?}",
                d.name,
                d.luid,
                d.bdf.as_deref().unwrap_or("—"),
                d.initial.telemetry.provider
            ));
            if response.changed() {
                if checked {
                    p.selected.insert(d.luid.clone());
                } else {
                    p.selected.remove(&d.luid);
                }
            }
        }
    }
    if p.inventory
        .iter()
        .any(|d| p.selected.contains(&d.luid) && d.precision == "min16float")
    {
        theme::label(
            ui,
            l.t(
                "min16float 只保證最低精度，實際運算可能使用 FP32。",
                "min16float is a precision floor. The GPU may execute in FP32.",
            ),
        );
    }
    refresh
}

fn workload(ui: &mut Ui, l: Lang, c: &mut Config) {
    ui.horizontal_wrapped(|ui| {
        theme::section_label(ui, l.t("VRAM 佔用", "VRAM target"));
        for pct in [75, 85, 92] {
            theme::tab_value(ui, &mut c.vram_pct, pct, &format!("{pct}%"));
        }
        ui.add(DragValue::new(&mut c.vram_pct).range(1..=100).suffix("%"))
            .on_hover_text(l.t(
                "依最新預算配置，預留至少 512 MiB。",
                "Uses the current memory budget with at least 512 MiB reserved.",
            ));
        ui.add_space(14.);
        theme::section_label(ui, l.t("測試時長", "Duration"));
        for (secs, name) in [(180, "3m"), (900, "15m"), (0, l.t("持續", "Continuous"))] {
            theme::tab_value(ui, &mut c.duration_secs, secs, name);
        }
        ui.add(
            DragValue::new(&mut c.duration_secs)
                .range(0..=86400)
                .suffix(" s"),
        )
        .on_hover_text(l.t("0 秒代表持續運行直到手動停止", "0 runs until stopped"));
    });
    ui.horizontal_wrapped(|ui| {
        theme::section_label(ui, l.t("運算比例", "Workload mix"));
        for (pct, name) in [
            (20, l.t("Q4 推論", "Q4 inference")),
            (50, l.t("均衡混合", "Balanced")),
            (100, l.t("純 FP16", "FP16 only")),
        ] {
            theme::tab_value(ui, &mut c.fp16_ratio_pct, pct, name);
        }
        ui.spacing_mut().slider_width = 145.;
        ui.add(Slider::new(&mut c.fp16_ratio_pct, 0..=100).show_value(false));
        let fp = c.fp16_ratio_pct.min(100);
        theme::mono(ui, &format!("FP16 {fp}% · Int4 {}%", 100 - fp));
    });
}

fn limits(ui: &mut Ui, l: Lang, c: &mut Config) {
    ui.horizontal_wrapped(|ui| {
        if c.mode != Mode::PcieMatrixOnly {
            ui.checkbox(
                &mut c.abort_on_sdc,
                l.t("發現算數錯位立即中止", "Stop on arithmetic mismatch"),
            );
            ui.add_space(12.);
        }
        let guards = [
            c.core_enabled,
            c.vram_enabled,
            c.per_gpu_enabled,
            c.total_enabled,
        ]
        .into_iter()
        .filter(|&v| v)
        .count();
        theme::label(
            ui,
            &format!(
                "{} {guards}/4  ·  {}",
                l.t("已設上限", "Limits set"),
                match c.on_trip {
                    ActionOnTrip::AbortOnTrip => l.t("安全中止", "Abort"),
                    ActionOnTrip::CooldownPause => l.t("超溫暫停", "Pause on heat"),
                }
            ),
        );
    });
    egui::CollapsingHeader::new(l.t("安全熔斷線", "Temperature & power limits"))
        .id_salt("ai.limits")
        .show(ui, |ui| thresholds(ui, l, c));
}

fn thresholds(ui: &mut Ui, l: Lang, c: &mut Config) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        for (label, enabled, value, range, unit) in [
            (
                l.t("核心", "Core"),
                &mut c.core_enabled,
                &mut c.max_core_temp_c,
                60.0..=100.0,
                " °C",
            ),
            (
                "VRAM / Hotspot",
                &mut c.vram_enabled,
                &mut c.max_vram_or_hotspot_temp_c,
                70.0..=115.0,
                " °C",
            ),
            (
                l.t("單卡", "Per GPU"),
                &mut c.per_gpu_enabled,
                &mut c.max_per_gpu_watts,
                50.0..=800.0,
                " W",
            ),
            (
                l.t("合計", "Total"),
                &mut c.total_enabled,
                &mut c.max_total_gpu_watts,
                100.0..=2500.0,
                " W",
            ),
        ] {
            ui.checkbox(enabled, label);
            ui.add_enabled(*enabled, DragValue::new(value).range(range).suffix(unit));
            ui.add_space(7.);
        }
    });
    ui.horizontal_wrapped(|ui| {
        theme::label(ui, l.t("持續超限", "Hold"));
        ui.add(
            DragValue::new(&mut c.trip_hold_secs)
                .range(0.0..=60.0)
                .speed(0.1)
                .suffix(" s"),
        );
        theme::tab_value(
            ui,
            &mut c.on_trip,
            ActionOnTrip::AbortOnTrip,
            l.t("安全中止", "Abort"),
        );
        theme::tab_value(
            ui,
            &mut c.on_trip,
            ActionOnTrip::CooldownPause,
            l.t("冷卻暫停", "Cooldown pause"),
        );
        if c.on_trip == ActionOnTrip::CooldownPause {
            theme::label(ui, l.t("降溫差", "Hysteresis"));
            ui.add(
                DragValue::new(&mut c.hysteresis_c)
                    .range(1.0..=30.0)
                    .suffix(" °C"),
            );
        }
    });
    theme::label(
        ui,
        l.t(
            "溫度高於上限 5°C 或功耗高於上限 15% 即觸發。功耗超限一律中止，冷卻只適用溫度，最長 60 秒。",
            "Trips immediately at +5°C or +15% power. Power always aborts. Thermal cooldown lasts up to 60 s.",
        ),
    );
}

pub(super) fn preview(ui: &mut Ui, l: Lang, p: &mut Panel) {
    if !p.inventory.is_empty() && p.probe.is_none() && p.probe_error.is_none() {
        theme::section_label(
            ui,
            l.t(
                "啟動前讀數 · 更新清單重新取樣",
                "Preflight readings · refresh list to resample",
            ),
        );
        for d in p.inventory.iter().filter(|d| p.selected.contains(&d.luid)) {
            let text = results::snapshot(&d.initial.telemetry);
            theme::mono(ui, &format!("GPU #{}  ·  {text}", d.gpu_index));
        }
    }
}
