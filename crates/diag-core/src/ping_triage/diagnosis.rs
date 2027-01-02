use super::{Category, Medium, PingRoute, Spike, Stats, Target, VecDeque, Verdict};

/// Require consecutive gateway anomalies with the same period. Looking for
/// arbitrary pairs in a dense burst would find a "period" in an outage.
pub fn periodic_scan_detected(times: impl IntoIterator<Item = i64>) -> bool {
    let mut previous = None::<i64>;
    let mut last_band = None;
    for current in times {
        if let Some(p) = previous.replace(current) {
            let band = match current.saturating_sub(p) {
                55000..=65000 => Some(60),
                115000..=125000 => Some(120),
                _ => None,
            };
            if band.is_some() && band == last_band {
                return true;
            }
            last_band = band;
        }
    }
    false
}

/// A repeated gap in *sent* sequence numbers can be caused by ICMP
/// shaping. It is not evidence of the application's own UDP loss rate.
fn regular_public_timeouts(spikes: &VecDeque<Spike>) -> Option<u64> {
    let mut prev = None;
    let mut stride = 0;
    let mut consecutive = 0;
    for s in spikes
        .iter()
        .filter(|s| s.target_kind == Target::Public && s.rtt_ms.is_none())
    {
        if let Some(last) = prev.replace(s.seq) {
            let d = s.seq.saturating_sub(last);
            consecutive = if d == stride { consecutive + 1 } else { 1 };
            stride = d;
            if d >= 2 && consecutive >= 3 {
                return Some(d);
            }
        }
    }
    None
}

pub fn diagnose(
    route: &PingRoute,
    gateway: &Stats,
    public: &Stats,
    spikes: &VecDeque<Spike>,
) -> Verdict {
    use Category::*;
    let wifi = matches!(route.medium, Medium::Wifi { .. });
    let periodic = wifi
        && periodic_scan_detected(
            spikes
                .iter()
                .filter(|e| {
                    matches!(e.target_kind, Target::Gateway | Target::Both)
                        && matches!(e.medium_snapshot, Medium::Wifi { .. })
                })
                .map(|s| s.timestamp_ms),
        );
    let mut v = Verdict {
        periodic_scan_detected: periodic,
        ..Verdict::default()
    };
    let both = spikes.iter().filter(|e| e.target_kind == Target::Both);
    let paired = both.clone().count();
    let hot = both.clone().find(|e| {
        e.cpu_total_pct.is_some_and(|x| x >= 95.) || e.cpu_max_core_pct.is_some_and(|x| x >= 98.)
    });
    let external = gateway.loss_pct == 0.
        && gateway.p99_ms.is_some_and(|v| v < 5.)
        && gateway.spike_count == 0
        && public.spike_count > 0;
    let scan = spikes
        .iter()
        .any(|s| s.wifi_scan_detected && matches!(s.target_kind, Target::Both | Target::Gateway));
    let rssi = spikes
        .iter()
        .filter(|s| matches!(s.target_kind, Target::Both | Target::Gateway))
        .filter_map(|s| s.rssi_drop_dbm)
        .max()
        .filter(|v| *v >= 10);
    let confirmed_lan = both
        .clone()
        .any(|e| matches!(e.medium_snapshot, Medium::WiredLan { .. }));
    let confirmed_wifi = both
        .clone()
        .any(|e| matches!(e.medium_snapshot, Medium::Wifi { .. }));
    let (category, headline, advice) = if gateway.sent == 0 || public.sent == 0 {
        (MixedOrInconclusive, "等待取樣", "確認目前路由及目標可用。")
    } else if spikes.is_empty() {
        (
            Healthy,
            "未觀察到跳 Ping 或丟包",
            "如遊戲仍有延遲，可加測實際遊戲伺服器。",
        )
    } else if gateway.received == 0 && public.received == 0 {
        (
            MixedOrInconclusive,
            "兩端均無 ICMP 回覆",
            "先確認網絡連線及 ICMP 回覆政策，再換目標覆測。",
        )
    } else if let Some(s) = hot {
        let pct = |v: Option<f64>| v.map_or_else(|| "—".to_string(), |p| format!("{p:.1}%"));
        v.evidence.push(format!(
            "同步異常時 CPU {} · 最高單核 {}",
            pct(s.cpu_total_pct),
            pct(s.cpu_max_core_pct)
        ));
        (
            LocalSystemCpuLoad,
            "同步延遲 · 疑似本機 CPU 高負載",
            "減少背景工作或限制遊戲幀率，再用相同目標覆測。",
        )
    } else if periodic || (wifi && (confirmed_wifi || scan || rssi.is_some())) {
        if periodic {
            v.evidence
                .push("至少三次 Gateway 異常間隔約 60 或 120 秒，符合週期性掃描特徵。".into());
        }
        if scan {
            v.evidence.push("前後 3 秒有 WLAN 掃描或漫遊紀錄。".into());
        }
        if let Some(db) = rssi {
            v.evidence.push(format!("訊號強度下降 {db} dB。"));
        }
        let title = if periodic {
            "Wi-Fi · 疑似 WLAN-AutoConfig 週期性背景掃描"
        } else if scan {
            "Wi-Fi · 同期有掃描或漫遊"
        } else if rssi.is_some() {
            "Wi-Fi · RSSI 驟降"
        } else {
            "Wi-Fi · 疑似本地無線鏈路延遲"
        };
        (
            LocalWifiOrScan,
            title,
            "插 LAN 線用同一目標覆測，對照 RSSI、漫遊及 WLAN-AutoConfig 事件。",
        )
    } else if confirmed_lan && matches!(route.medium, Medium::WiredLan { .. }) {
        if both.clone().any(|s| s.speed_dropped) {
            v.evidence.push("異常時協商速率低於測試開始時。".into());
        }
        if both
            .clone()
            .filter_map(|s| s.mib_delta)
            .any(|m| m.in_errors > 0 || m.out_errors > 0)
        {
            v.evidence
                .push("同期有線介面 MIB 收發錯誤計數增加。".into());
        }
        if route.lan_eee_enabled == Some(true) {
            v.evidence.push("作用中介面啟用 EEE 省電。".into());
        }
        if let Some(ev) = both.clone().flat_map(|s| &s.correlated_events).next() {
            v.evidence.push(format!("同期事件 · {ev}"));
        }
        (
            LocalLanOrCable,
            "LAN · 疑似本地鏈路、網線或路由器",
            "換 Cat5e/Cat6 網線及路由器埠，核對協商速率、EEE、驅動和 NDIS 重設。",
        )
    } else if external {
        v.evidence.push(format!(
            "Gateway P99 {:.1} ms · 無丟包，公網異常 {} 次。",
            gateway.p99_ms.unwrap_or_default(),
            public.spike_count
        ));
        (
            IspOrExternalRoute,
            if route.split_route {
                "Gateway 穩定 · 優先排查 VPN 或外網路徑"
            } else {
                "Gateway 穩定 · 優先排查外網路由或 ISP"
            },
            "換公網目標及時段覆測，對照光貓、寬頻上行流量及遊戲伺服器路由。",
        )
    } else if spikes.iter().all(|s| s.target_kind == Target::Custom) {
        (
            MixedOrInconclusive,
            "只見自訂目標異常",
            "比較同區其他遊戲伺服器，核實對方是否回覆 ICMP。",
        )
    } else {
        (
            MixedOrInconclusive,
            "證據不足或來源混合",
            "對照 Gateway、外網及遊戲伺服器，延長測試並換目標比較。",
        )
    };
    if route.split_route && !spikes.is_empty() {
        v.evidence
            .push("公網與 Gateway 經不同介面，需分開核對 VPN、外網路徑與實體網卡。".into());
    }
    if gateway.loss_pct == 0.
        && gateway.spike_count == 0
        && let Some(step) = regular_public_timeouts(spikes)
    {
        v.evidence.push(format!("公網連續多次每 {step} 輪逾時一次，可能與 ICMP 回覆頻率限制有關，不能推斷相同遊戲丟包率。"));
        v.next_checks
            .push("調低探測頻率，另選公網目標，並對照遊戲內實際丟包數據。".into());
    }
    if paired > 0 {
        v.evidence
            .push(format!("Gateway 及公網同一輪異常 {paired} 次。"));
    }
    if gateway.received == 0
        || public.received == 0
        || (route.custom_ip.is_some()
            && spikes
                .iter()
                .any(|s| s.target_kind == Target::Custom && s.rtt_ms.is_none()))
    {
        v.evidence
            .push("ICMP 可能被限制或忽略，無回覆未必代表遊戲封包遺失。".into());
    }
    v.category = category;
    v.headline = headline.into();
    v.next_checks.push(advice.into());
    v
}
