use super::*;

fn outcome(result: Outcome) -> Color32 {
    match result {
        Outcome::Running => TEXT,
        Outcome::Pass => GREEN,
        Outcome::Fail => RED,
        Outcome::AbortedWatchdog | Outcome::Cancelled => AMBER,
    }
}

fn metric(ui: &mut Ui, title: &str, reading: &str, color: Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.;
        ui.add(
            egui::Label::new(RichText::new(title).color(MUTED).size(theme::SECTION_SIZE))
                .truncate(),
        )
        .on_hover_text(title);
        let size = if reading.len() > 11 { 14. } else { 24. };
        ui.add(egui::Label::new(mono(reading, color).size(size)).truncate())
            .on_hover_text(reading);
    });
}

fn sticks_summary(r: &Report) -> String {
    let Some(m) = &r.smbios_snapshot else {
        return "—".into();
    };
    let sticks = m.sticks.iter().filter(|v| v.populated).collect::<Vec<_>>();
    let mut parts = Vec::new();
    if let Some(first) = sticks.first() {
        if let Some(cap) = first.capacity_mib
            && sticks.iter().all(|v| v.capacity_mib == Some(cap))
            && cap % 1024 == 0
        {
            parts.push(format!("{}×{} GiB", sticks.len(), cap / 1024));
        } else if let Some(total) = m.total_capacity_mib {
            parts.push(format!("{:.1} GiB", total as f64 / 1024.));
        }
        if let Some(rate) = first.configured_speed_mts
            && sticks.iter().all(|v| v.configured_speed_mts == Some(rate))
        {
            parts.push(format!("{rate} MT/s"));
        }
        if let Some(mv) = first.configured_voltage_mv
            && sticks.iter().all(|v| v.configured_voltage_mv == Some(mv))
        {
            parts.push(format!("{:.3} V", f32::from(mv) / 1000.));
        }
    }
    if parts.is_empty() {
        format!("{}/{} DIMM", sticks.len(), m.slot_count)
    } else {
        parts.join(" · ")
    }
}

fn warnings(ui: &mut Ui, l: Lang, r: &Report) {
    if r.suspected_cpu_or_imc_flag {
        ui.horizontal_wrapped(|ui| {
            theme::badge(ui, l.t("疑似 CPU / IMC", "Check CPU / IMC"), AMBER);
            ui.colored_label(
                MUTED,
                l.t(
                    "核心快檢或 WHEA 19 出現異常，暫無法定位至記憶體模組。",
                    "Core check or WHEA 19 flagged. Memory module attribution is inconclusive.",
                ),
            );
        });
    }
    if let Some(warning) = r.thermal_warnings.last() {
        ui.horizontal_wrapped(|ui| {
            theme::badge(ui, l.t("溫度警告", "Thermal warning"), AMBER);
            ui.label(mono(
                format!(
                    "{} · {:.1} °C · ×{}",
                    warning.sensor_name,
                    warning.temp_c,
                    r.thermal_warnings.len()
                ),
                TEXT,
            ));
            theme::label(
                ui,
                l.t("不計入 RAM 錯誤", "Excluded from the RAM error count"),
            );
        });
    }
    if let Some(w) = r.watchdog_events.last() {
        ui.horizontal_wrapped(|ui| {
            theme::badge(ui, "Watchdog", AMBER);
            ui.label(mono(w, MUTED));
        });
    }
    if let Some(w) = r
        .warnings
        .iter()
        .find(|w| w.as_str() == "RAM:TemperatureInterrupted")
        .or_else(|| r.warnings.first())
    {
        let explanation = match w.as_str() {
            "RAM:NotAllPagesLocked" => l.t(
                "僅部分記憶體或沒有頁面鎖定，可能受分頁影響。",
                "Not all pages are locked. Paging may affect results.",
            ),
            "RAM:LargePagesFallback" => l.t(
                "部分或全部配置已改用 4 KiB 分頁。",
                "Some or all allocations fell back to 4 KiB pages.",
            ),
            "RAM:HybridTopologyUnavailable" => l.t(
                "未偵測到混核拓撲，已改用全核。",
                "No hybrid topology detected. Using all cores.",
            ),
            "RAM:CacheFlushUnavailable" => {
                l.t("未能使用快取清除指令。", "Cache eviction unavailable.")
            }
            "RAM:TemperatureUnavailable" => {
                l.t("沒有可用溫度讀數。", "No temperature readings available.")
            }
            "RAM:TemperatureInterrupted" => l.t(
                "溫度監測曾中斷，已保留先前的溫度警告。",
                "Temperature monitoring was interrupted. Earlier warnings are retained.",
            ),
            "RAM:WHEA19Unavailable" => l.t("未能核對 WHEA 19 增量。", "WHEA 19 delta unavailable."),
            "RAM:SMBIOSUnavailable" => {
                l.t("未能讀取 SMBIOS Type 17。", "SMBIOS Type 17 unavailable.")
            }
            "RAM:MaxErrorCount" => l.t(
                "已達錯誤上限，測試提早停止。",
                "Error limit reached. Test stopped early.",
            ),
            _ => w.as_str(),
        };
        ui.horizontal_wrapped(|ui| {
            theme::badge(
                ui,
                &format!("{} ×{}", l.t("警告", "Warnings"), r.warnings.len()),
                AMBER,
            );
            theme::label(ui, explanation);
        })
        .response
        .on_hover_text(r.warnings.join("\n"));
    }
}

fn banner(ui: &mut Ui, l: Lang, r: &Report, p: Option<&Progress>) {
    section(ui, |ui| {
        let end = r.ended_at_utc.unwrap_or(r.started_at_utc);
        let secs = p.map_or_else(
            || (end - r.started_at_utc).num_milliseconds() as f64 / 1000.,
            |p| p.elapsed_secs,
        );
        ui.horizontal_wrapped(|ui| {
            theme::badge(ui, r.result.as_str(), outcome(r.result));
            if let Some(p) = p {
                heading(ui, p.pattern_id.as_str());
                ui.label(mono(
                    format!("{}/{}  ·  {}", p.pattern_index, p.pattern_count, p.phase),
                    MUTED,
                ));
            } else {
                let zone = crate::clock::get(ui);
                ui.label(mono(
                    zone.tagged(r.started_at_utc, "%Y-%m-%d %H:%M:%S"),
                    MUTED,
                ));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(mono(elapsed(secs), TEXT));
                if let Some(p) = p {
                    ui.label(mono(live_percent(p.fraction), TEXT));
                }
            });
        });
        if let Some(p) = p
            && p.fraction.is_finite()
        {
            bar(ui, p.fraction, DATA_SERIES, theme::BG_ACTIVE, 4.);
        } else {
            theme::divider(ui);
        }
        let pages = match r.allocation_mode.as_str() {
            "LargePages2MiB" => "2 MiB Large",
            "Standard4KiB" => "4 KiB Standard",
            "Mixed2MiB4KiB" => "2 MiB + 4 KiB",
            "" => "—",
            s => s,
        };
        ui.columns(4, |cols| {
            metric(
                &mut cols[0],
                &format!("{} · {pages}", l.t("已配置", "Allocated")),
                &format!("{} MiB", r.allocated_mib),
                TEXT,
            );
            let pass = p.map_or(r.passes_completed, |p| p.pass);
            metric(
                &mut cols[1],
                l.t("輪次", "Passes"),
                &format!("{pass} / {}", r.config.passes),
                TEXT,
            );
            metric(
                &mut cols[2],
                l.t("RAM 錯誤", "RAM errors"),
                &r.total_errors.to_string(),
                if r.total_errors == 0 { TEXT } else { RED },
            );
            metric(
                &mut cols[3],
                l.t("清除時間 · 執行緒總和", "Flush · worker sum"),
                &format!("{:.3} s", r.total_flush_secs),
                TEXT,
            );
        });
        let threads = format!("{} T · {}", r.threads_used, schedule(l, r.scheduling_used));
        ui.horizontal_wrapped(|ui| {
            theme::label(ui, "SMBIOS");
            ui.label(mono(sticks_summary(r), TEXT));
            theme::label(ui, &threads);
            let p = r
                .core_types
                .iter()
                .filter(|entry| entry.ends_with(" P"))
                .count();
            let e = r
                .core_types
                .iter()
                .filter(|entry| entry.ends_with(" E"))
                .count();
            if p + e > 0 {
                ui.label(mono(format!("{p}P + {e}E"), TEXT))
                    .on_hover_text(r.core_types.join(" / "));
            } else if !r.core_types.is_empty() {
                ui.label(mono("CPU", TEXT))
                    .on_hover_text(r.core_types.join(" / "));
            }
            theme::label(
                ui,
                &format!("{} MiB {}", r.virtual_locked_mib, l.t("鎖定", "locked")),
            );
        });
        ui.horizontal_wrapped(|ui| {
            let cached = p.is_some_and(|p| p.pattern_id == Pattern::CacheCoherencyContention)
                || r.config.patterns() == [Pattern::CacheCoherencyContention];
            let color = if !cached && r.cache_bypass_used == Cache::Off {
                AMBER
            } else {
                MUTED
            };
            theme::badge(
                ui,
                if cached {
                    "Kept Cached (By Design)"
                } else {
                    cache(l, r.cache_bypass_used)
                },
                color,
            );
            let name = |x: &str| {
                if x.is_empty() {
                    "—".to_owned()
                } else {
                    x.to_owned()
                }
            };
            let path = format!(
                "{} + {} · {} B",
                name(&r.write_primitive_used),
                name(&r.flush_primitive_used),
                r.cache_line_size_bytes
            );
            if cached {
                ui.label(mono(
                    l.t("一致性測試 · 不清除快取", "Coherency · no eviction"),
                    color,
                ))
                .on_hover_text(path);
            } else {
                ui.label(mono(path, TEXT));
            }
            for (name, temp) in &r.latest_temperatures {
                ui.label(mono(
                    format!("{name} {temp:.1} °C"),
                    if *temp >= r.config.thermal_warn_c {
                        AMBER
                    } else {
                        TEXT
                    },
                ));
            }
        });
        warnings(ui, l, r);
    });
}

fn bar(ui: &mut Ui, fraction: f32, tint: Color32, rest: Color32, h: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 0., rest);
    if fraction > 0. {
        let mut fill = r;
        fill.set_width((r.width() * fraction.min(1.)).max(1.));
        p.rect_filled(fill, 0., tint);
    }
}

fn distribution(ui: &mut Ui, l: Lang, r: &Report) {
    section(ui, |ui| {
        let cols = if ui.available_width() < 820. { 2 } else { 3 };
        let split = |ui: &mut Ui| {
            let (up, down) = (r.flip_0_to_1_count, r.flip_1_to_0_count);
            let total = up as f64 + down as f64;
            theme::label(ui, l.t("錯位極性", "Flip polarity"));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 16.;
                for (label, n, tint) in [("0→1", up, DATA_SERIES), ("1→0", down, AMBER)] {
                    let share = if total > 0. {
                        format!("  {:.1}%", 100. * n as f64 / total)
                    } else {
                        String::new()
                    };
                    ui.label(mono(
                        format!("{label}  {n}{share}"),
                        if n > 0 { tint } else { TEXT_MUTED },
                    ));
                }
            });
            bar(
                ui,
                if total > 0. {
                    (up as f64 / total) as f32
                } else {
                    0.
                },
                DATA_SERIES,
                if total > 0. { AMBER } else { theme::BG_ACTIVE },
                4.,
            );
        };
        let mask = |ui: &mut Ui| {
            metric(
                ui,
                "Bits in Error Mask",
                &r.bits_in_error_mask_hex,
                if r.total_errors > 0 { RED } else { TEXT },
            );
        };
        let core = |ui: &mut Ui| {
            theme::label(
                ui,
                l.t(
                    "L1 快檢失敗 · WHEA 19 增量",
                    "L1 check failures · WHEA 19 delta",
                ),
            );
            ui.label(mono(
                format!(
                    "{}  ·  {}",
                    r.l1_self_check_failures,
                    value(r.whea19_delta_count)
                ),
                if r.suspected_cpu_or_imc_flag {
                    AMBER
                } else {
                    TEXT
                },
            ));
        };
        ui.columns(cols, |cells| {
            mask(&mut cells[0]);
            split(&mut cells[1]);
            if cols == 3 {
                core(&mut cells[2]);
            }
        });
        if cols == 2 {
            ui.horizontal_wrapped(core);
        }
        let max = r
            .byte_lane_error_counts
            .iter()
            .copied()
            .max()
            .unwrap_or(0)
            .max(1);
        ui.horizontal(|ui| {
            theme::label(ui, "Byte Lane");
            ui.add_space(3.);
            ui.columns(8, |cells| {
                for (i, c) in cells.iter_mut().enumerate() {
                    let n = r.byte_lane_error_counts[i];
                    let detail = (i * 8..(i + 1) * 8)
                        .map(|bit| format!("Bit {bit:02}   {}", r.bit_error_counts[bit]))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let ink = if n > 0 { RED } else { TEXT_MUTED };
                    c.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.;
                        ui.add(egui::Label::new(mono(format!("#{i}  {n}"), ink)).truncate());
                        bar(ui, n as f32 / max as f32, ink, theme::BG_ACTIVE, 4.);
                    })
                    .response
                    .on_hover_text(detail);
                }
            });
        });
    });
}

fn patterns(ui: &mut Ui, l: Lang, r: &Report) {
    let widths = [34., 9., 12., 13., 13., 19.];
    line(
        ui,
        widths,
        [
            Cell::new(l.t("演算法", "Pattern")),
            Cell::number(l.t("次數", "Runs")),
            Cell::number("GB/s"),
            Cell::number(l.t("耗時 s", "Time s")),
            Cell::number("Σ Flush s"),
            Cell::number(l.t("錯誤", "Errors")),
        ],
        theme::ROW_HEIGHT,
        Row::Header,
    );
    for id in r.config.patterns() {
        let p = r.per_pattern_stats.iter().find(|v| v.pattern_id == id);
        let n = p.map(|p| p.errors);
        let tint = if n.unwrap_or_default() > 0 {
            RED
        } else {
            TEXT_MUTED
        };
        let f = |v: Option<f64>| {
            v.filter(|x| x.is_finite())
                .map_or("—".into(), |n| format!("{n:.3}"))
        };
        line(
            ui,
            widths,
            [
                Cell::code(id.as_str()).tint(TEXT),
                Cell::number(value(p.map(|p| p.runs))),
                Cell::number(f(p.map(|p| p.bandwidth_gbps))),
                Cell::number(f(p.map(|p| p.duration_secs))),
                Cell::number(f(p.map(|p| p.flush_secs))),
                Cell::number(value(n)).tint(tint),
            ],
            theme::ROW_HEIGHT,
            Row::Data,
        );
        let note = p
            .map(|p| p.note.as_str())
            .filter(|note| !note.is_empty())
            .unwrap_or(match id {
                Pattern::CacheCoherencyContention => "Kept Cached (By Design)",
                Pattern::RowHammerBestEffort => {
                    "Best-effort virtual-address simulation (non-bare-metal)"
                }
                _ => "",
            });
        if !note.is_empty() {
            ui.label(mono(note, MUTED));
        }
    }
}

fn errors(ui: &mut Ui, l: Lang, r: &Report) {
    let widths = [8., 26., 22., 14., 12., 18.];
    line(
        ui,
        widths,
        [
            Cell::number(l.t("輪次", "Pass")),
            Cell::new(l.t("演算法", "Pattern")),
            Cell::code(l.t("虛擬偏移", "Offset")),
            Cell::new("Group / CPU"),
            Cell::new("L1"),
            Cell::code("Δ bytes"),
        ],
        theme::ROW_HEIGHT,
        Row::Header,
    );
    for e in &r.error_samples {
        let test = match e.l1_self_check_passed {
            Some(true) => "OK",
            Some(false) => "FAIL",
            None => "—",
        };
        let class = match e.reread_class {
            Reread::TransientOrReadError => "TransientOrReadError",
            Reread::PersistentOrWriteError => "PersistentOrWriteError",
            Reread::UnstableMultipleValues => "UnstableMultipleValues",
            Reread::Skipped => "Skipped",
        };
        line(
            ui,
            widths,
            [
                Cell::number(e.pass.to_string()),
                Cell::code(e.pattern_id.as_str()),
                Cell::code(format!("0x{:X}", e.byte_offset)),
                Cell::code(format!("{} / {}", e.processor_group, e.logical_processor)),
                Cell::code(test).tint(if test == "FAIL" { RED } else { TEXT }),
                Cell::code(value(e.offset_delta_from_prev)),
            ],
            theme::ROW_HEIGHT,
            Row::Data,
        );
        ui.horizontal_wrapped(|ui| {
            theme::badge(ui, class, AMBER);
            for (name, hex, color) in [
                (l.t("預期", "Expected"), e.expected_hex.as_str(), MUTED),
                (l.t("首次", "First"), e.actual_hex.as_str(), RED),
                (
                    l.t("重讀", "Reread"),
                    e.reread_hex.as_deref().unwrap_or("—"),
                    TEXT,
                ),
            ] {
                ui.label(mono(format!("{name}  {hex}"), color));
            }
        });
        theme::divider(ui);
    }
    ui.add_space(5.);
    theme::label(ui, l.t(
        "偏移量以測試區起點計算，不提供實體位址或故障 DIMM 定位。",
        "Offsets are relative to the test allocation. Physical addresses and DIMM attribution are unavailable.",
    ));
}

fn sticks(ui: &mut Ui, l: Lang, r: &Report) {
    let Some(mem) = &r.smbios_snapshot else {
        theme::label(
            ui,
            l.t("未取得 SMBIOS Type 17", "SMBIOS Type 17 unavailable"),
        );
        return;
    };
    let w = [16., 14., 13., 12., 18., 27.];
    line(
        ui,
        w,
        [
            Cell::new(l.t("插槽", "Slot")),
            Cell::number("MiB"),
            Cell::number("MT/s"),
            Cell::number("mV"),
            Cell::new(l.t("廠商", "Vendor")),
            Cell::new(l.t("型號", "Part number")),
        ],
        theme::ROW_HEIGHT,
        Row::Header,
    );
    for dimm in &mem.sticks {
        line(
            ui,
            w,
            [
                Cell::new(dimm.device_locator.as_deref().unwrap_or("—")),
                Cell::number(value(dimm.capacity_mib)),
                Cell::number(value(dimm.configured_speed_mts)),
                Cell::number(value(dimm.configured_voltage_mv)),
                Cell::new(dimm.manufacturer.as_deref().unwrap_or("—")),
                Cell::code(if dimm.populated {
                    dimm.part_number.as_deref().unwrap_or("—")
                } else {
                    l.t("空置", "Empty")
                }),
            ],
            theme::ROW_HEIGHT,
            Row::Data,
        );
    }
}

fn events(ui: &mut Ui, r: &Report) {
    for t in &r.thermal_warnings {
        let stamp = crate::clock::get(ui).tagged(t.timestamp_utc, "%m-%d %H:%M:%S");
        warning_row(ui, |ui| {
            ui.label(mono(stamp, TEXT_MUTED));
            ui.label(mono(&t.sensor_name, MUTED));
            ui.label(mono(format!("{:.1} °C", t.temp_c), TEXT));
            ui.label(mono(&t.message, MUTED));
        });
    }
    for e in r.watchdog_events.iter().chain(&r.warnings) {
        warning_row(ui, |ui| {
            ui.label(mono(e, TEXT));
        });
    }
}

fn warning_row(ui: &mut Ui, render: impl FnOnce(&mut Ui)) {
    let bounds = Rect::from_min_size(
        ui.cursor().min,
        vec2(ui.available_width(), theme::ROW_HEIGHT),
    );
    if ui.rect_contains_pointer(bounds) {
        ui.painter().rect_filled(bounds, 0., theme::BG_SUBTLE);
    }
    let row = ui
        .horizontal_wrapped(|ui| {
            ui.set_min_height(theme::ROW_HEIGHT);
            let mark = ui.allocate_space(vec2(10., 18.)).1;
            ui.painter().circle_filled(mark.center(), 3., AMBER);
            render(ui);
        })
        .response
        .rect;
    ui.painter().hline(
        bounds.x_range(),
        row.bottom() - 0.5,
        (1., theme::BORDER_HAIRLINE),
    );
}

pub(super) fn report(ui: &mut Ui, l: Lang, r: &Report, p: Option<&Progress>, detail: &mut Detail) {
    banner(ui, l, r, p);
    // Workers count errors immediately but merge the samples, bit mask and
    // per-lane counters only when all threads finish the current pattern.
    let pending = if p.is_some() {
        let merged = r
            .per_pattern_stats
            .iter()
            .fold(0u64, |n, s| n.saturating_add(s.errors));
        r.total_errors.saturating_sub(merged)
    } else {
        0
    };
    if pending > 0 {
        theme::notice(
            ui,
            AMBER,
            format!("{pending} · {}", l.t(
            "本項新增錯誤。錯位分佈及樣本會在本項結束後更新。",
            "New errors in this pattern. Distribution and samples update when the pattern ends.",
        )),
        );
    }
    if pending == 0 || pending < r.total_errors {
        distribution(ui, l, r);
    }
    section(ui, |ui| {
        let n = r.thermal_warnings.len() + r.watchdog_events.len() + r.warnings.len();
        ui.horizontal_wrapped(|ui| {
            theme::tab_value(ui, detail, Detail::Patterns, l.t("演算法", "Patterns"));
            if theme::count_tab(
                ui,
                *detail == Detail::Errors,
                l.t("錯位樣本", "Samples"),
                r.error_samples.len(),
                Some(RED),
            )
            .clicked()
            {
                *detail = Detail::Errors;
            }
            theme::tab_value(ui, detail, Detail::Sticks, "SMBIOS");
            if theme::count_tab(
                ui,
                *detail == Detail::Events,
                l.t("警告", "Warnings"),
                n,
                Some(AMBER),
            )
            .clicked()
            {
                *detail = Detail::Events;
            }
        });
        ui.spacing_mut().item_spacing.y = 1.;
        match detail {
            Detail::Patterns => patterns(ui, l, r),
            Detail::Errors if r.error_samples.is_empty() && pending > 0 => {
                theme::label(ui, l.t("等待彙整錯位樣本", "Collecting error samples"))
            }
            Detail::Errors if r.error_samples.is_empty() => {
                theme::label(ui, l.t("沒有錯位樣本", "No error samples"))
            }
            Detail::Errors => errors(ui, l, r),
            Detail::Sticks => sticks(ui, l, r),
            Detail::Events if n == 0 => theme::label(ui, l.t("沒有警告", "No warnings")),
            Detail::Events => events(ui, r),
        }
    });
}

pub(super) fn external(ui: &mut Ui, l: Lang, r: &External) {
    section(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            heading(
                ui,
                l.t(
                    "外部 UEFI 測試結果 — MemTest86",
                    "External UEFI Memory Test (MemTest86)",
                ),
            );
            let status = r.result_status.as_deref().unwrap_or("—");
            let tint = match status.to_ascii_uppercase().as_str() {
                "PASS" | "PASSED" if r.total_errors.unwrap_or_default() == 0 => GREEN,
                "FAIL" | "FAILED" => RED,
                _ => MUTED,
            };
            theme::badge(ui, status, tint);
            theme::label(ui, l.t("唯讀", "Read only"));
        });
        let stamp = crate::clock::get(ui).tagged(r.imported_at_utc, "%Y-%m-%d %H:%M:%S");
        ui.horizontal_wrapped(|ui| {
            ui.label(mono(&r.source_filename, TEXT));
            theme::label(
                ui,
                &format!(
                    "{}  ·  {}  ·  {stamp}",
                    value(r.tool_version.as_ref()),
                    value(r.edition.as_ref())
                ),
            );
        });
        ui.columns(4, |cols| {
            metric(
                &mut cols[0],
                l.t("已完成輪次", "Completed passes"),
                &value(r.passes_completed),
                TEXT,
            );
            metric(
                &mut cols[1],
                l.t("總錯誤", "Errors"),
                &value(r.total_errors),
                if r.total_errors.is_some_and(|n| n > 0) {
                    RED
                } else {
                    TEXT
                },
            );
            metric(
                &mut cols[2],
                l.t("ECC 已修正", "ECC corrected"),
                &value(r.ecc_corrected),
                TEXT,
            );
            metric(
                &mut cols[3],
                l.t("ECC 未修正", "ECC uncorrected"),
                &value(r.ecc_uncorrected),
                if r.ecc_uncorrected.is_some_and(|n| n > 0) {
                    RED
                } else {
                    TEXT
                },
            );
        });
        theme::divider(ui);
        ui.columns(3, |cols| {
            metric(
                &mut cols[0],
                "Bits in Error Mask",
                &value(r.bits_in_error_mask_hex.as_ref()),
                TEXT,
            );
            metric(
                &mut cols[1],
                l.t("最低錯誤位址", "Lowest error address"),
                &value(r.lowest_error_addr.as_ref()),
                TEXT,
            );
            metric(
                &mut cols[2],
                l.t("最高錯誤位址", "Highest error address"),
                &value(r.highest_error_addr.as_ref()),
                TEXT,
            );
        });
    });
    section(ui, |ui| {
        heading(ui, l.t("各測試錯誤數", "Errors by test"));
        ui.spacing_mut().item_spacing.y = 2.;
        if r.per_test_errors.is_empty() {
            theme::label(ui, "—");
        }
        for (name, &n) in &r.per_test_errors {
            line(
                ui,
                [78., 22.],
                [
                    Cell::code(name),
                    Cell::number(n.to_string()).tint(if n > 0 { RED } else { TEXT }),
                ],
                theme::ROW_HEIGHT,
                Row::Data,
            );
        }
    });
    section(ui, |ui| {
        heading(ui, l.t("報告標記的 DIMM", "DIMMs flagged in the report"));
        if r.failing_dimms.is_empty() {
            theme::label(ui, "—");
        }
        for item in &r.failing_dimms {
            warning_row(ui, |ui| {
                ui.label(mono(item, TEXT));
            });
        }
        ui.add_space(14.);
        heading(ui, l.t("最近錯誤樣本", "Recent errors"));
        if r.recent_error_samples.is_empty() {
            theme::label(ui, "—");
        }
        for item in &r.recent_error_samples {
            ui.label(mono(item, TEXT));
        }
    });
}
