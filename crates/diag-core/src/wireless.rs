//! Evidence is scoped to an explicit wireless inspection or watch session.
use diag_model::{
    KnownErrorMatchCriteria, KnownErrorsIndex, UsbAnomalyDevice, WirelessAdapterInfo as Adapter,
    WirelessDiagnosticsReport as Report, WirelessEventRecord, WirelessIncident,
    WirelessQuadrant as Q, WirelessQuadrantAssessment as Assessment,
};

#[cfg(windows)]
use crate::{DiagController, DiagEvent, TaskHandle};
#[cfg(windows)]
use chrono::{DateTime, TimeDelta, Utc};
#[cfg(windows)]
use std::{io, sync::Arc};

#[cfg(any(windows, test))]
mod changes;
#[cfg(windows)]
mod watch;
#[cfg(windows)]
pub use watch::WirelessWatch;
mod export;

pub fn evaluate_wireless_quadrant(r: &Report) -> Assessment {
    let wifi = r.wifi_adapters.iter().any(Adapter::online);
    let bt = r.bluetooth_adapters.iter().any(Adapter::online);
    let usb = r.usb_anomalies.iter().any(UsbAnomalyDevice::suspect_43);
    let bth = r.recent_events.iter().any(|e| {
        matches!(e.event_id, 3 | 17) && e.provider.to_ascii_lowercase().ends_with("bthusb")
    });
    let disabled = r.bthserv_start_type.eq_ignore_ascii_case("disabled")
        || r.bluetooth_adapters
            .iter()
            .any(|a| a.bthserv_start_type.eq_ignore_ascii_case("disabled"));
    let radio = r
        .wifi_adapters
        .iter()
        .chain(&r.bluetooth_adapters)
        .any(|a| a.online() && matches!(a.radio_state.as_str(), "Off" | "Disabled"));
    let intermittent = r
        .recent_events
        .iter()
        .filter(|e| {
            e.event_id == 8003 && e.provider.to_ascii_lowercase().ends_with("wlan-autoconfig")
        })
        .take(3)
        .count()
        >= 3
        || r.recent_events.iter().any(|e| {
            let provider = e.provider.to_ascii_lowercase();
            let name = provider
                .strip_prefix("microsoft-windows-")
                .unwrap_or(&provider);
            name.starts_with("netwtw")
                || name.starts_with("mtkwl")
                || name.starts_with("rtwlane")
                || name.ends_with("bthport")
                || (name.ends_with("wlan-autoconfig")
                    && (matches!(e.event_id, 8002 | 4003)
                        || (e.event_id == 10002 && matches!(e.level, 1..=3))))
                || (name.ends_with("ndis") && e.event_id == 10400)
        });
    let (quadrant_id, headline, cause, checks) = match (wifi, bt) {
        (false, true) => (
            Q::WifiDownBtOk,
            "Wi-Fi 控制器未就緒 · 藍牙在線",
            "優先查 Wi-Fi 驅動、PCIe 端、插槽與 ASPM 省電。USB 網卡則先核對 USB 連接。",
            [
                "對照 WHEA 17 的裝置位址，僅有事件編號不足以定位無線卡。",
                "比較關閉 PCIe 連結狀態省電前後的行為，核對或回退 Wi-Fi 驅動。",
            ],
        ),
        (true, false) => (
            Q::WifiOkBtDown,
            "Wi-Fi 在線 · 藍牙控制器未就緒",
            "複合無線卡的藍牙端可能經內部 USB 連接，亦可能是獨立 USB 藍牙裝置。",
            [
                "核對 USB 控制器及選擇性暫停，檢查藍牙驅動。",
                "完全關機斷電後再試。PCIe 轉接卡請按主機板手冊核對內置 USB 9-pin 線。",
            ],
        ),
        (false, false) => (
            Q::BothDown,
            "未找到可用的 Wi-Fi 或藍牙控制器",
            "先確認主機配備兩種功能。若曾同時在線，考慮 M.2 供電、接點、主機板線路或過熱。",
            [
                "核對隱藏裝置與 BIOS 設定。關機並斷電後才按手冊檢查無線卡接點。",
                "用失聯哨兵對照正常負載與壓力測試期間的溫度及掉線時間。",
            ],
        ),
        (true, true) if usb || bth || disabled || radio || intermittent => (
            Q::BothPresentWithIssues,
            "兩個控制器均在線 · 請核對異常紀錄或設定",
            "檢查驅動、省電設定及天線。2.4 GHz 同頻或鄰近 USB 3.0 裝置也可能造成干擾。",
            [
                "對照異常時間及事件來源，區分控制器掉線和一般網絡中斷。",
                "確認天線連接，比較 5 GHz 或遠離 USB 3.0 裝置時的表現。",
            ],
        ),
        (true, true) => (
            Q::Healthy,
            "Wi-Fi 與藍牙控制器在線",
            "未見明顯控制器異常。省電風險另列，未連上網絡不等同控制器失聯。",
            ["如有間歇性斷線，可開啟失聯哨兵。", ""],
        ),
    };
    let mut a = Assessment {
        quadrant_id,
        headline: headline.into(),
        likely_causes: vec![cause.into()],
        next_checks: checks
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
    };
    if disabled {
        a.next_checks.insert(
            0,
            "bthserv 已停用，先確認 Bluetooth Support Service 設定。".into(),
        )
    }
    if radio {
        a.next_checks
            .insert(0, "發現射頻關閉，先核對飛航模式及無線電開關。".into())
    }
    if bth {
        a.likely_causes.insert(
            0,
            "BTHUSB 有紀錄，請對照藍牙失聯時間及 USB 匯流排狀態。".into(),
        );
    }
    if !bth {
        for (id, note) in [
            (
                18,
                "BTHUSB 18 涉及藍牙驗證資料儲存，單憑這筆紀錄不能判定控制器失聯。",
            ),
            (34, "BTHUSB 34 涉及低功耗周邊角色支援，不代表控制器已移除。"),
        ] {
            if r.recent_events
                .iter()
                .any(|e| e.event_id == id && e.provider.to_ascii_lowercase().ends_with("bthusb"))
            {
                a.likely_causes.push(note.into());
            }
        }
    }
    if usb {
        a.likely_causes.insert(
            0,
            "USB Code 43 · 疑似藍牙通道。未知 USB 裝置亦可能來自其他周邊，需核對實體連接。".into(),
        );
    }
    if r.wifi_adapters
        .iter()
        .chain(&r.bluetooth_adapters)
        .any(|a| a.is_present && a.cm_prob_code == 22)
    {
        a.next_checks
            .insert(0, "裝置管理員顯示 Code 22，先確認是否刻意停用裝置。".into());
    }
    a
}

pub fn apply_event_rule(e: &mut WirelessEventRecord, index: &KnownErrorsIndex) {
    let m = KnownErrorMatchCriteria {
        event_channel: Some(e.channel.clone()),
        event_id: Some(e.event_id),
        keyword_contains: Some(e.provider.clone()),
        ..Default::default()
    };
    let hit = index.find(&m);
    e.rule_id = hit.map(|r| r.id.clone());
    e.summary = hit.map(|r| r.spec.clone()).unwrap_or_else(|| {
        match e.event_id {
            8003 => "Wi-Fi 已中斷連線，可能包含手動切換",
            8002 => "Wi-Fi 連線失敗",
            10400 => "NDIS 網絡介面重設",
            219 | 411 => "裝置驅動載入或啟動異常",
            _ => "請按事件來源核對 Windows 原始紀錄",
        }
        .into()
    });
}

#[cfg(windows)]
fn local(t: DateTime<Utc>) -> String {
    crate::DisplayClock(true).plain(t, "%Y-%m-%d %H:%M:%S%.3f")
}
#[cfg(windows)]
fn now() -> DateTime<Utc> {
    std::time::SystemTime::now().into()
}

#[cfg(windows)]
fn events(
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    wifi: &[Adapter],
    bt: &[Adapter],
    lan: &[diag_model::LanAdapterInfo],
    index: &KnownErrorsIndex,
) -> (Vec<WirelessEventRecord>, Vec<String>) {
    let ids: Vec<_> = wifi
        .iter()
        .chain(bt)
        .map(|a| a.instance_id.as_str())
        .chain(lan.iter().map(|a| a.instance_id.as_str()))
        .collect();
    let (raw, warnings) = diag_events::wireless::collect(start, end, &ids);
    let records = raw
        .into_iter()
        .map(|r| {
            let mut e = WirelessEventRecord {
                timestamp_utc: r.timestamp_utc,
                timestamp_local: local(r.timestamp_utc),
                channel: r.channel.unwrap_or_default(),
                event_record_id: r.event_record_id,
                provider: r.provider,
                event_id: r.event_id,
                level: r.level,
                ..Default::default()
            };
            apply_event_rule(&mut e, index);
            e
        })
        .collect();
    (records, warnings)
}

#[cfg(windows)]
impl DiagController {
    pub fn inspect_wireless(&self, days: u32) -> io::Result<Report> {
        if !(1..=365).contains(&days) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Wireless:Days"));
        }
        let mut r = diag_platform::wireless::collect_inventory();
        let at = now();
        r.collected_at_local = local(at);
        r.days = days;
        let (recent, warnings) = events(
            at - TimeDelta::days(days.into()),
            at,
            &r.wifi_adapters,
            &r.bluetooth_adapters,
            &r.lan_adapters,
            &self.known_errors_snapshot(),
        );
        r.recent_events = recent;
        r.warnings.extend(warnings);
        for a in r.lan_adapters.iter().filter(|a| a.is_speed_degraded) {
            r.warnings.push(format!("LAN_SPEED_100_MBPS · {} · {} Mbps · 請核對 Cat5e / Cat6 線材、水晶頭及路由器埠速率。",a.name,a.link_speed_mbps.unwrap_or_default()));
        }
        r.quadrant = evaluate_wireless_quadrant(&r);
        if !r.inventory_available {
            r.quadrant.headline = "無法讀取完整裝置清單 · 暫不判定硬件失聯".into();
            r.quadrant.likely_causes.clear();
            r.quadrant.next_checks = vec!["請檢查裝置枚舉權限，再重新掃描。".into()];
        }
        Ok(r)
    }
    pub fn start_wireless_inspection(&self, days: u32) -> io::Result<TaskHandle> {
        let c = self.clone();
        TaskHandle::start("wireless-inspect", move |_, _| {
            Ok(DiagEvent::WirelessInspected(Arc::new(
                c.inspect_wireless(days)?,
            )))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_service_stops_and_capability_events_are_only_context() {
        let mut r = Report {
            inventory_available: true,
            ..Default::default()
        };
        let online = Adapter {
            is_present: true,
            ..Default::default()
        };
        r.wifi_adapters.push(online.clone());
        r.bluetooth_adapters.push(online);
        for (provider, id) in [
            ("BTHUSB", 18),
            ("BTHUSB", 34),
            ("Microsoft-Windows-WLAN-AutoConfig", 4001),
            ("Microsoft-Windows-WLAN-AutoConfig", 10002),
            ("Microsoft-Windows-WLAN-AutoConfig", 8003),
        ] {
            r.recent_events.push(WirelessEventRecord {
                provider: provider.into(),
                event_id: id,
                level: 4,
                ..Default::default()
            });
        }
        assert_eq!(evaluate_wireless_quadrant(&r).quadrant_id, Q::Healthy);
        r.recent_events
            .extend(vec![r.recent_events.last().unwrap().clone(); 2]);
        assert_eq!(
            evaluate_wireless_quadrant(&r).quadrant_id,
            Q::BothPresentWithIssues
        );
    }

    #[test]
    fn five_quadrants_distinguish_ghosts_radio_and_usb() {
        let mut r = Report {
            inventory_available: true,
            ..Default::default()
        };
        let online = Adapter {
            is_present: true,
            ..Default::default()
        };
        let q = |r: &Report| evaluate_wireless_quadrant(r).quadrant_id;
        assert_eq!(q(&r), Q::BothDown);
        r.bluetooth_adapters.push(online.clone());
        r.wifi_adapters.push(Adapter {
            cm_prob_code: 45,
            ..Default::default()
        });
        assert_eq!(q(&r), Q::WifiDownBtOk);
        r.wifi_adapters.push(online);
        r.power_audit.push(diag_model::PowerAuditItem {
            risk_level: diag_model::PowerRiskLevel::Warning,
            ..Default::default()
        });
        r.recent_events.push(WirelessEventRecord {
            provider: "WHEA-Logger".into(),
            event_id: 17,
            ..Default::default()
        });
        assert_eq!(q(&r), Q::Healthy);
        r.bthserv_start_type = "Disabled".into();
        assert_eq!(q(&r), Q::BothPresentWithIssues);
        r.bthserv_start_type.clear();
        r.recent_events.push(WirelessEventRecord {
            provider: "BTHUSB".into(),
            event_id: 17,
            ..Default::default()
        });
        assert_eq!(q(&r), Q::BothPresentWithIssues);
        r.usb_anomalies.push(UsbAnomalyDevice {
            is_present: true,
            descriptor_failure: true,
            cm_prob_code: 43,
            ..Default::default()
        });
        r.bluetooth_adapters[0].cm_prob_code = 10;
        let a = evaluate_wireless_quadrant(&r);
        assert_eq!(a.quadrant_id, Q::WifiOkBtDown);
        assert!(a.likely_causes[0].contains("USB Code 43"));
        r.wifi_adapters[1].cm_prob_code = 43;
        assert_eq!(q(&r), Q::BothDown);
    }
}
