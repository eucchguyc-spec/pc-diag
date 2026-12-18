use super::*;
use diag_model::{CacheBypassMode, RamTestResult};

fn or_dash(v: Option<impl Display>) -> String {
    v.map_or_else(|| "—".to_owned(), |x| x.to_string())
}

fn details(w: &mut dyn Write, items: &[(&str, String)]) -> io::Result<()> {
    write!(w, "<dl>")?;
    for (label, value) in items {
        writeln!(
            w,
            "<div><dt>{}</dt><dd>{}</dd></div>",
            Esc(label),
            Esc(value)
        )?;
    }
    writeln!(w, "</dl>")
}

fn table<const N: usize>(
    w: &mut dyn Write,
    headers: [&str; N],
    rows: impl IntoIterator<Item = [String; N]>,
) -> io::Result<()> {
    writeln!(w, "<div class=scroll><table><thead><tr>")?;
    for cell in headers {
        write!(w, "<th scope=col>{}</th>", Esc(cell))?;
    }
    writeln!(w, "</tr></thead><tbody>")?;
    for row in rows {
        write!(w, "<tr>")?;
        for cell in row {
            write!(w, "<td>{}</td>", Esc(&cell))?;
        }
        writeln!(w, "</tr>")?;
    }
    writeln!(w, "</tbody></table></div>")
}

fn header(w: &mut dyn Write, r: &RamTestReport) -> io::Result<()> {
    let class = match r.result {
        RamTestResult::Pass => "pass",
        RamTestResult::Fail => "fail",
        _ => "warn",
    };
    writeln!(
        w,
        r#"<!doctype html><html lang="zh-Hant"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<title>pc-diag · RAM 診斷報告</title><style>{}</style></head><body><main>
<header><b>pc-diag &nbsp; / &nbsp; RAM</b><span>Windows · User Mode &nbsp; · &nbsp; UTC</span></header>
<section class=hero><div class=heading><div><h1>系統記憶體診斷</h1><p>{} &nbsp; → &nbsp; {}</p></div><strong class="result {class}">{}</strong></div>"#,
        include_str!("report.css"),
        Esc(&r.started_at_utc.to_rfc3339()),
        Esc(&or_dash(r.ended_at_utc.map(|x| x.to_rfc3339()))),
        Esc(r.result.as_str())
    )?;
    details(
        w,
        &[
            ("實際配置 · MiB", r.allocated_mib.to_string()),
            (
                "完成輪次",
                format!("{} / {}", r.passes_completed, r.config.passes),
            ),
            ("完成項目", r.patterns_completed.to_string()),
            ("錯位總數", r.total_errors.to_string()),
            ("溫度警告", r.thermal_warnings.len().to_string()),
        ],
    )?;
    writeln!(w, "</section>")?;
    if r.suspected_cpu_or_imc_flag {
        writeln!(
            w,
            "<section class=notice><h2 class=warn>CPU / IMC 相關跡象</h2><p>L1 快檢或 WHEA 19 增量出現異常。錯位原因仍需交叉驗證。</p></section>"
        )?;
    }
    writeln!(w, "<section><h2>執行環境</h2>")?;
    details(
        w,
        &[
            ("測試方案", suite_name(&r.config.suite).into()),
            ("頁面模式", r.allocation_mode.clone()),
            ("鎖定 · MiB", r.virtual_locked_mib.to_string()),
            ("執行緒數", r.threads_used.to_string()),
            ("實際排程", format!("{:?}", r.scheduling_used)),
            ("核心類型", r.core_types.join(" · ")),
            ("快取模式 · 實際", format!("{:?}", r.cache_bypass_used)),
            ("快取列 · B", r.cache_line_size_bytes.to_string()),
            ("寫入原語", r.write_primitive_used.clone()),
            ("快取清除原語", r.flush_primitive_used.clone()),
            ("Flush · s", format!("{:.6}", r.total_flush_secs)),
            ("Bit Fade · s", r.config.bit_fade_wait_secs.to_string()),
            ("溫度警告 · °C", format!("{:.1}", r.config.thermal_warn_c)),
            ("錯誤上限", r.config.max_error_count.to_string()),
        ],
    )?;
    if r.cache_bypass_used == CacheBypassMode::Off {
        writeln!(w, "<p class='warn note'>快取繞過已停用，結果只供對照。</p>")?;
    }
    writeln!(w, "</section>")
}

fn evidence(w: &mut dyn Write, r: &RamTestReport) -> io::Result<()> {
    writeln!(
        w,
        "<div class=columns><section><h2>位元錯誤 · Bits in Error Mask</h2>"
    )?;
    let flips = r.flip_0_to_1_count as f64 + r.flip_1_to_0_count as f64;
    let polarity = |n: u64| {
        if flips == 0. {
            n.to_string()
        } else {
            format!("{n} · {:.1}%", 100. * n as f64 / flips)
        }
    };
    details(
        w,
        &[
            ("Bits in Error Mask", r.bits_in_error_mask_hex.clone()),
            ("0 → 1", polarity(r.flip_0_to_1_count)),
            ("1 → 0", polarity(r.flip_1_to_0_count)),
            ("L1 快檢失敗", r.l1_self_check_failures.to_string()),
            ("WHEA 19 增量", or_dash(r.whea19_delta_count)),
        ],
    )?;
    writeln!(w, "<div class=bits>")?;
    for (bit, n) in r.bit_error_counts.iter().enumerate() {
        let class = if *n > 0 { "hit" } else { "clear" };
        write!(
            w,
            "<div><small>B{bit}</small><code class={class}>{n}</code></div>"
        )?;
    }
    writeln!(
        w,
        "</div></section><section><h2>Byte Lane · 翻轉位元數</h2>"
    )?;
    let max = r
        .byte_lane_error_counts
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .max(1);
    for (idx, n) in r.byte_lane_error_counts.iter().copied().enumerate() {
        let pct = 100. * n as f64 / max as f64;
        writeln!(
            w,
            r#"<div class=lane><code>Lane #{idx}</code><span><i style="width:{pct:.2}%"></i></span><code>{n}</code></div>"#
        )?;
    }
    writeln!(
        w,
        "<p class=note>每組涵蓋 8 個位元。長度依最高計數縮放。統計按初次讀值計算。</p></section></div>"
    )
}

fn warnings(w: &mut dyn Write, r: &RamTestReport) -> io::Result<()> {
    if !r.thermal_warnings.is_empty() || !r.latest_temperatures.is_empty() {
        writeln!(w, "<section><h2>溫度 · °C</h2>")?;
        if !r.latest_temperatures.is_empty() {
            table(
                w,
                ["感測器", "最後讀數"],
                r.latest_temperatures
                    .iter()
                    .map(|(name, t)| [name.clone(), format!("{t:.1}")]),
            )?;
        }
        if !r.thermal_warnings.is_empty() {
            writeln!(w, "<p class='warn note'>溫度警告不計入 RAM 錯誤。</p>")?;
            table(
                w,
                ["UTC", "感測器", "溫度", "警告"],
                r.thermal_warnings.iter().map(|e| {
                    [
                        e.timestamp_utc.to_rfc3339(),
                        e.sensor_name.clone(),
                        format!("{:.1}", e.temp_c),
                        e.message.clone(),
                    ]
                }),
            )?;
        }
        writeln!(w, "</section>")?;
    }
    for (title, events) in [("Watchdog", &r.watchdog_events), ("來源警告", &r.warnings)] {
        if !events.is_empty() {
            writeln!(w, "<section class=notice><h2 class=warn>{title}</h2>")?;
            for e in events {
                writeln!(w, "<p>{}</p>", Esc(e))?;
            }
            writeln!(w, "</section>")?;
        }
    }
    Ok(())
}

pub(super) fn render(w: &mut dyn Write, r: &RamTestReport) -> io::Result<()> {
    header(w, r)?;
    writeln!(w, "<section><h2>記憶體插槽 · SMBIOS Type 17</h2>")?;
    if let Some(s) = &r.smbios_snapshot {
        writeln!(
            w,
            "<p>總容量 {} MiB &nbsp; · &nbsp; {} 個插槽</p>",
            or_dash(s.total_capacity_mib),
            s.slot_count
        )?;
        table(
            w,
            ["插槽", "已安裝", "MiB", "MT/s", "mV", "製造商", "型號"],
            s.sticks.iter().map(|d| {
                [
                    or_dash(d.device_locator.as_ref()),
                    if d.populated { "是" } else { "否" }.into(),
                    or_dash(d.capacity_mib),
                    or_dash(d.configured_speed_mts),
                    or_dash(d.configured_voltage_mv),
                    or_dash(d.manufacturer.as_ref()),
                    or_dash(d.part_number.as_ref()),
                ]
            }),
        )?;
    } else {
        writeln!(w, "<p>未能取得 SMBIOS 資料</p>")?;
    }
    writeln!(w, "</section>")?;
    evidence(w, r)?;
    writeln!(w, "<section><h2>各測試項目</h2>")?;
    table(
        w,
        [
            "演算法",
            "次數",
            "讀寫 bytes",
            "時間 s",
            "Flush s",
            "GB/s",
            "錯位",
            "備註",
        ],
        r.per_pattern_stats.iter().map(|p| {
            [
                p.pattern_id.as_str().to_owned(),
                p.runs.to_string(),
                p.bytes_processed.to_string(),
                format!("{:.4}", p.duration_secs),
                format!("{:.6}", p.flush_secs),
                format!("{:.3}", p.bandwidth_gbps),
                p.errors.to_string(),
                pattern_note(p),
            ]
        }),
    )?;
    writeln!(
        w,
        "<p class=note>頻寬按實際讀寫量與經過時間計算。Flush 為各執行緒清除時間總和，可大於經過時間，不會額外累計傳輸量。</p></section>"
    )?;
    if !r.error_samples.is_empty() {
        writeln!(
            w,
            "<section class=samples><h2>錯位樣本 · Double-Read</h2><p>位置及差距使用測試區內的位元組偏移。最多顯示 100 筆。</p>"
        )?;
        table(
            w,
            [
                "輪次",
                "項目",
                "偏移",
                "差距",
                "預期",
                "初讀",
                "複讀",
                "分類",
                "群組 / CPU",
                "L1",
            ],
            r.error_samples.iter().take(100).map(|e| {
                [
                    e.pass.to_string(),
                    e.pattern_id.as_str().into(),
                    format!("0x{:X}", e.byte_offset),
                    or_dash(e.offset_delta_from_prev),
                    e.expected_hex.clone(),
                    e.actual_hex.clone(),
                    or_dash(e.reread_hex.as_ref()),
                    format!("{:?}", e.reread_class),
                    format!("{} / {}", e.processor_group, e.logical_processor),
                    or_dash(
                        e.l1_self_check_passed
                            .map(|yes| if yes { "PASS" } else { "FAIL" }),
                    ),
                ]
            }),
        )?;
        writeln!(w, "</section>")?;
    }
    warnings(w, r)?;
    writeln!(
        w,
        "<footer><p>{LIMITATION}</p><p>{ECC}</p></footer></main></body></html>"
    )
}
