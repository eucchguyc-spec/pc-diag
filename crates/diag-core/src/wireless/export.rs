//! Export immutable evidence. Neither format polls hardware or re-queries a log.
use crate::{
    DiagController, DiagEvent, TaskHandle,
    export::{cell, table, value},
};
use chrono::{DateTime, Utc};
use diag_model::{
    UsbAnomalyDevice, WirelessAdapterInfo as Adapter, WirelessDiagnosticsReport as Report,
    WirelessEventRecord, WirelessIncident,
};
use serde::Serialize;
use std::{
    io::{self, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

impl DiagController {
    pub fn export_wireless(&self, report: Arc<Report>) -> io::Result<TaskHandle> {
        self.wireless_pair("wireless", report, report_markdown)
    }

    pub fn export_wireless_incident(
        &self,
        incident: Arc<WirelessIncident>,
    ) -> io::Result<TaskHandle> {
        self.wireless_pair("wireless-incident", incident, incident_markdown)
    }

    fn wireless_pair<T: Serialize + Send + Sync + 'static>(
        &self,
        prefix: &'static str,
        record: Arc<T>,
        render: fn(&mut dyn Write, &T) -> io::Result<()>,
    ) -> io::Result<TaskHandle> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let paths = self.paths.clone();
        TaskHandle::start("diag-wireless-export", move |_, _| {
            let at = DateTime::<Utc>::from(SystemTime::now())
                .format("%Y%m%dT%H%M%S%.9fZ")
                .to_string();
            let md = loop {
                let seq = NEXT.fetch_add(1, Ordering::Relaxed);
                let name = format!("{prefix}-{at}-{}-{seq}.md", std::process::id());
                let file = PathBuf::from("reports").join(name);
                let checked = paths.output_path(&file)?;
                if !checked.try_exists()? && !checked.with_extension("json").try_exists()? {
                    break file;
                }
            };
            // Save the raw evidence first so it survives an interrupted Markdown write.
            paths.save(&md.with_extension("json"), |writer| {
                serde_json::to_writer_pretty(&mut *writer, record.as_ref())?;
                writeln!(writer)
            })?;
            paths.save(&md, |writer| render(writer, record.as_ref()))?;
            Ok(DiagEvent::Saved(paths.base().join(md)))
        })
    }
}

fn radios(
    out: &mut dyn Write,
    wifi: &[Adapter],
    bt: &[Adapter],
    usb: &[UsbAnomalyDevice],
) -> io::Result<()> {
    for (label, adapters) in [("Wi-Fi", wifi), ("藍牙", bt)] {
        if adapters.is_empty() {
            writeln!(out, "\n## {label}\n\n未取得控制器紀錄。")?;
            continue;
        }
        table(
            out,
            label,
            [
                "控制器",
                "PnP",
                "Code",
                "介面",
                "VID / PID",
                "晶片廠牌",
                "連線",
                "無線電",
                "驅動供應商",
                "版本",
                "日期",
                "裝置執行個體",
            ],
            adapters.iter().map(|a| {
                [
                    a.name.clone(),
                    if a.is_present {
                        "在線"
                    } else {
                        "已中斷（幽靈）"
                    }
                    .into(),
                    a.cm_prob_code.to_string(),
                    a.interface_type.clone(),
                    format!("{} / {}", value(a.vid.as_deref()), value(a.pid.as_deref())),
                    a.chip_vendor.clone(),
                    a.link_state.clone(),
                    a.radio_state.clone(),
                    value(a.driver_provider.as_deref()),
                    value(a.driver_version.as_deref()),
                    value(a.driver_date.as_deref()),
                    a.instance_id.clone(),
                ]
            }),
        )?;
    }
    table(
        out,
        "USB 異常",
        [
            "節點",
            "狀態",
            "Code",
            "疑似藍牙通道",
            "描述元失敗",
            "裝置執行個體",
        ],
        usb.iter().map(|u| {
            [
                u.name.clone(),
                if u.is_present { "在線" } else { "已中斷" }.into(),
                u.cm_prob_code.to_string(),
                yes(u.suspected_bt_channel).into(),
                yes(u.descriptor_failure).into(),
                u.instance_id.clone(),
            ]
        }),
    )
}

fn yes(flag: bool) -> &'static str {
    if flag { "是" } else { "否" }
}

fn events(
    out: &mut dyn Write,
    rows: &[WirelessEventRecord],
    warnings: &[String],
) -> io::Result<()> {
    if rows.is_empty() {
        writeln!(out, "\n## 關聯事件\n\n未取得相符紀錄。")?;
    }
    table(
        out,
        "關聯事件",
        [
            "本機時間",
            "來源",
            "事件 ID",
            "頻道",
            "Record ID",
            "摘要",
            "規則",
        ],
        rows.iter().map(|e| {
            [
                e.timestamp_local.clone(),
                e.provider.clone(),
                e.event_id.to_string(),
                e.channel.clone(),
                value(e.event_record_id),
                e.summary.clone(),
                value(e.rule_id.as_deref()),
            ]
        }),
    )?;
    table(
        out,
        "採集限制",
        ["說明"],
        warnings.iter().map(|w| [w.clone()]),
    )
}

fn lan_table(out: &mut dyn Write, adapters: &[diag_model::LanAdapterInfo]) -> io::Result<()> {
    table(
        out,
        "有線網卡 (LAN)",
        [
            "名稱",
            "狀態",
            "Code",
            "LUID",
            "Mbps / 最大",
            "協商降速",
            "錯誤 In/Out",
            "丟棄 In/Out",
            "Bytes Rx/Tx",
            "VID:PID",
            "晶片",
            "驅動商",
            "版本",
            "日期",
            "執行個體",
        ],
        adapters.iter().map(|a| {
            let m = a.mib_counters;
            let counts = |x, y| {
                if a.mib_available {
                    format!("{x} / {y}")
                } else {
                    "—".into()
                }
            };
            [
                a.name.clone(),
                if a.is_present {
                    format!("{:?}", a.oper_status)
                } else {
                    "Ghost".into()
                },
                a.cm_prob_code.to_string(),
                value((a.interface_luid != 0).then_some(a.interface_luid)),
                format!(
                    "{} / {}",
                    value(a.link_speed_mbps),
                    value(a.max_capability_mbps)
                ),
                yes(a.is_speed_degraded).into(),
                counts(m.in_errors, m.out_errors),
                counts(m.in_discards, m.out_discards),
                counts(m.rx_bytes, m.tx_bytes),
                value(a.vid_pid.as_deref()),
                value(a.chipset_hint.as_deref()),
                value(a.driver_provider.as_deref()),
                value(a.driver_version.as_deref()),
                value(a.driver_date.as_deref()),
                a.instance_id.clone(),
            ]
        }),
    )
}

fn report_markdown(out: &mut dyn Write, r: &Report) -> io::Result<()> {
    writeln!(
        out,
        "# 網絡與藍牙體檢\n\n{} · 過去 {} 日",
        cell(&r.collected_at_local),
        r.days
    )?;
    writeln!(
        out,
        "\n## 判讀\n\n{}（{:?}）",
        cell(&r.quadrant.headline),
        r.quadrant.quadrant_id
    )?;
    for (label, rows) in [
        ("可能原因", &r.quadrant.likely_causes),
        ("建議檢查", &r.quadrant.next_checks),
    ] {
        for row in rows {
            writeln!(out, "\n- {label} · {}", cell(row))?;
        }
    }
    writeln!(
        out,
        "\n裝置盤點完整 · {}　藍牙周邊盤點完整 · {}",
        yes(r.inventory_available),
        yes(r.peripherals_available)
    )?;
    writeln!(
        out,
        "\nbthserv · {} / {}",
        cell(&r.bthserv_status),
        cell(&r.bthserv_start_type)
    )?;
    lan_table(out, &r.lan_adapters)?;
    radios(
        out,
        &r.wifi_adapters,
        &r.bluetooth_adapters,
        &r.usb_anomalies,
    )?;
    table(
        out,
        "藍牙周邊",
        ["名稱", "已連線"],
        r.peripherals
            .iter()
            .map(|p| [p.name.clone(), yes(p.connected).into()]),
    )?;
    table(
        out,
        "電源與服務",
        ["項目", "目前設定", "風險", "說明"],
        r.power_audit.iter().map(|a| {
            [
                a.label.clone(),
                a.current_value.clone(),
                format!("{:?}", a.risk_level),
                a.explanation.clone(),
            ]
        }),
    )?;
    events(out, &r.recent_events, &r.warnings)
}

fn incident_markdown(out: &mut dyn Write, incident: &WirelessIncident) -> io::Result<()> {
    writeln!(
        out,
        "# 網絡與藍牙失聯現場紀錄 #{}\n\n{} · {:?} · {}",
        incident.id,
        cell(&incident.timestamp_local),
        incident.kind,
        cell(&incident.trigger)
    )?;
    writeln!(out, "\n{}", cell(&incident.detail))?;
    let Some(s) = &incident.snapshot else {
        return writeln!(out, "\n此紀錄沒有控制器失聯快照。");
    };
    let window = if s.window_complete {
        "已完成前後 30 秒採集"
    } else {
        "前後 30 秒採集未完成，事件可能不齊"
    };
    writeln!(out, "\n{window} · 新增 USB Code 43 · {}", yes(s.new_usb_43))?;
    let t = &s.temperatures;
    let temp = |v: Option<f32>| {
        v.filter(|c| c.is_finite())
            .map_or_else(|| "N/A".to_owned(), |c| format!("{c:.1} °C"))
    };
    table(
        out,
        "失聯時溫度",
        ["CPU", "GPU", "主機板", "系統"],
        [[
            temp(t.cpu_c),
            temp(t.gpu_c),
            temp(t.board_c),
            temp(t.system_c),
        ]],
    )?;
    if let Some(a) = &s.previous_lan {
        writeln!(
            out,
            "\n上次 LAN 狀態 · {} · {:?} · {} Mbps",
            cell(&a.name),
            a.oper_status,
            value(a.link_speed_mbps)
        )?;
    }
    if let Some(m) = s.lan_mib_delta {
        writeln!(
            out,
            "\nMIB 增量 · 錯誤 In/Out +{} / +{} · 丟棄 +{} / +{} · Bytes Rx/Tx +{} / +{}",
            m.in_errors, m.out_errors, m.in_discards, m.out_discards, m.rx_bytes, m.tx_bytes
        )?;
    }
    lan_table(out, &s.lan)?;
    radios(out, &s.wifi, &s.bluetooth, &s.usb_anomalies)?;
    events(out, &s.events, &s.warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::WirelessDropoutSnapshot;

    #[test]
    fn incident_marks_an_incomplete_window_and_escapes_provider_and_device_text() {
        let incident = WirelessIncident {
            detail: "<script>\r\n[link](file)".into(),
            snapshot: Some(WirelessDropoutSnapshot {
                wifi: vec![Adapter {
                    name: "Adapter|R".into(),
                    ..Default::default()
                }],
                new_usb_43: true,
                events: vec![WirelessEventRecord {
                    provider: "a|b\nnext".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut buf = vec![];
        incident_markdown(&mut buf, &incident).unwrap();
        let md = String::from_utf8(buf).unwrap();
        assert!(md.contains("採集未完成") && md.contains("新增 USB Code 43 · 是"));
        assert!(md.contains("N/A") && !md.contains("<script>"));
        assert!(md.contains(r"Adapter\|R") && md.contains(r"a\|b next") && !md.contains("[link]"));
    }

    #[cfg(windows)]
    #[test]
    fn two_exports_write_independent_matching_pairs_to_portable_reports() {
        let here = std::env::current_exe().unwrap();
        let dir = tempfile::tempdir_in(here.parent().unwrap()).unwrap();
        let ctrl = DiagController::new(
            crate::AppConfig::default(),
            crate::PortablePaths::new(dir.path()),
        );
        let report = Arc::new(Report {
            days: 14,
            warnings: vec!["<missing>".into()],
            ..Default::default()
        });
        let tasks = [
            ctrl.export_wireless(report.clone()).unwrap(),
            ctrl.export_wireless(report.clone()).unwrap(),
        ];
        let mut names = Vec::new();
        for task in tasks {
            let rx = task.events.clone();
            task.join().unwrap();
            let DiagEvent::Saved(md) = rx.recv().unwrap() else {
                panic!("expected Saved")
            };
            assert_eq!(md.parent().unwrap(), dir.path().join("reports"));
            assert!(
                std::fs::read_to_string(&md)
                    .unwrap()
                    .contains("&lt;missing&gt;")
            );
            let parsed: Report =
                serde_json::from_slice(&std::fs::read(md.with_extension("json")).unwrap()).unwrap();
            assert_eq!(&parsed, report.as_ref());
            names.push(md);
        }
        assert_ne!(names[0], names[1]);
    }
}
