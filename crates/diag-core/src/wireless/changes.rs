use super::{Adapter, Report, WirelessIncident};
use diag_model::{WirelessChange as Kind, WirelessDropoutSnapshot};

fn matches(a: &Adapter, b: &Adapter) -> bool {
    a.instance_id.eq_ignore_ascii_case(&b.instance_id)
}

fn lost(old: &[Adapter], new: &[Adapter]) -> Vec<String> {
    old.iter()
        .filter(|a| a.online())
        .filter_map(|a| {
            let status = match new.iter().find(|b| matches(a, b)) {
                Some(b) if b.online() => return None,
                Some(b) if b.cm_prob_code == 22 => "Code 22 · 已停用，可能是手動操作".to_owned(),
                Some(b) if b.cm_prob_code > 0 => format!("Code {}", b.cm_prob_code),
                _ => "已移除".into(),
            };
            Some(format!("{} · {status}", a.name))
        })
        .collect()
}

// Preserve removed IDs for native event correlation without inventing Code 45.
fn captured(old: &[Adapter], new: &[Adapter]) -> Vec<Adapter> {
    let mut rows = new.to_vec();
    for a in old.iter().filter(|a| a.online()) {
        if !new.iter().any(|b| matches(a, b)) {
            rows.push(Adapter {
                is_present: false,
                status: "Removed".into(),
                link_state: "Unknown".into(),
                radio_state: "Unknown".into(),
                ..a.clone()
            });
        }
    }
    rows
}

pub(super) fn detect(old: &Report, new: &Report) -> Vec<WirelessIncident> {
    if !old.inventory_available || !new.inventory_available {
        return Vec::new();
    }
    let wifi = lost(&old.wifi_adapters, &new.wifi_adapters);
    let bt = lost(&old.bluetooth_adapters, &new.bluetooth_adapters);
    let suspicious: Vec<_> = new
        .usb_anomalies
        .iter()
        .filter(|u| {
            u.unknown_code_43()
                && !old.usb_anomalies.iter().any(|p| {
                    p.unknown_code_43() && p.instance_id.eq_ignore_ascii_case(&u.instance_id)
                })
        })
        .collect();
    let new_usb_43 = !suspicious.is_empty();
    let mut out = Vec::new();
    if !wifi.is_empty() || !bt.is_empty() || new_usb_43 {
        let trigger = match (wifi.is_empty(), bt.is_empty()) {
            (false, false) => "Wi-Fi 與藍牙同時失聯",
            (false, true) => "Wi-Fi 控制器失聯",
            (true, false) => "藍牙控制器失聯",
            _ => "新增 USB Code 43",
        };
        let mut details = wifi;
        details.extend(bt);
        details.extend(
            suspicious
                .iter()
                .map(|u| format!("{} · USB Code 43（關聯待核對）", u.name)),
        );
        return vec![WirelessIncident {
            kind: Kind::ControllerDropout,
            trigger: trigger.into(),
            detail: details.join(" / "),
            snapshot: Some(WirelessDropoutSnapshot {
                wifi: captured(&old.wifi_adapters, &new.wifi_adapters),
                bluetooth: captured(&old.bluetooth_adapters, &new.bluetooth_adapters),
                lan: new.lan_adapters.clone(),
                usb_anomalies: new.usb_anomalies.clone(),
                new_usb_43,
                warnings: new.warnings.clone(),
                ..Default::default()
            }),
            ..Default::default()
        }];
    }
    for a in new
        .wifi_adapters
        .iter()
        .chain(&new.bluetooth_adapters)
        .filter(|a| a.online())
    {
        if !old
            .wifi_adapters
            .iter()
            .chain(&old.bluetooth_adapters)
            .any(|b| b.online() && matches(a, b))
        {
            out.push(WirelessIncident {
                kind: Kind::ControllerRestored,
                trigger: "控制器上線".into(),
                detail: a.name.clone(),
                ..Default::default()
            });
        }
    }
    if old.peripherals_available
        && new.peripherals_available
        && old.bluetooth_adapters.iter().any(|a| {
            a.online()
                && new
                    .bluetooth_adapters
                    .iter()
                    .any(|b| b.online() && matches(a, b))
        })
    {
        for (a, b, kind, label) in [
            (old, new, Kind::PeripheralDisconnect, "周邊斷線"),
            (new, old, Kind::PeripheralReconnect, "周邊重連"),
        ] {
            for peripheral in a.peripherals.iter().filter(|d| d.connected) {
                if !b.peripherals.iter().any(|p| {
                    p.connected && p.instance_id.eq_ignore_ascii_case(&peripheral.instance_id)
                }) {
                    out.push(WirelessIncident {
                        kind,
                        trigger: label.into(),
                        detail: peripheral.name.clone(),
                        ..Default::default()
                    });
                }
            }
        }
    }
    out
}

/// Keep MIB baselines separate from Bluetooth and USB enumeration quality.
/// A failed read does not turn a live link into a disconnect.
#[derive(Default)]
pub(super) struct LanEdges {
    last: std::collections::BTreeMap<String, diag_model::LanAdapterInfo>,
    down: std::collections::BTreeMap<String, chrono::DateTime<chrono::Utc>>,
}

impl LanEdges {
    pub fn observe(
        &mut self,
        r: &Report,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Vec<WirelessIncident> {
        use diag_model::LanOperStatus as Status;
        let mut out = Vec::new();
        if !r.lan_inventory_available && !r.inventory_available {
            return out;
        }
        let mut current = std::collections::BTreeMap::new();
        for a in &r.lan_adapters {
            let id = a.instance_id.to_ascii_uppercase();
            if a.online()
                && a.oper_status == Status::Unknown
                && let Some(old) = self.last.get(&id).filter(|p| p.online())
            {
                current.insert(id, old.clone());
            } else {
                current.insert(id, a.clone());
            }
        }
        for (id, old) in &self.last {
            let new = current.get(id);
            if let Some(a) = new.filter(|a| a.online() && a.oper_status == Status::Up)
                && let Some(when) = self.down.remove(id)
            {
                let ms = (at - when).num_milliseconds().max(0);
                let brief = if (1000..=5000).contains(&ms) {
                    " · 1–5 s 瞬斷"
                } else {
                    ""
                };
                out.push(WirelessIncident {
                    kind: Kind::LanLinkRestored,
                    lan_instance_id: Some(a.instance_id.clone()),
                    lan_recovery_ms: Some(ms as u64),
                    trigger: "LAN 鏈路恢復".into(),
                    detail: format!("{} · {:.2} s{brief}", a.name, ms as f64 / 1000.),
                    ..Default::default()
                });
            }
            if !old.online() {
                continue;
            }
            let (kind, trigger, mut detail) = match new {
                Some(a) if !a.online() => (
                    Kind::LanControllerDropout,
                    "LAN 控制器失聯",
                    if a.cm_prob_code == 22 {
                        "Code 22 · 已停用，可能是手動操作".into()
                    } else if a.cm_prob_code != 0 {
                        format!("Code {}", a.cm_prob_code)
                    } else {
                        "已移除".into()
                    },
                ),
                None => (
                    Kind::LanControllerDropout,
                    "LAN 控制器失聯",
                    "已移除".into(),
                ),
                Some(a)
                    if old.oper_status == Status::Up
                        && matches!(a.oper_status, Status::Down | Status::Disconnected) =>
                {
                    self.down.insert(id.clone(), at);
                    (
                        Kind::LanLinkFlap,
                        "LAN 鏈路中斷",
                        format!("Up → {:?}", a.oper_status),
                    )
                }
                Some(a) if old.oper_status == Status::Up && a.oper_status == Status::Up => {
                    if let Some((before, after)) = old
                        .link_speed_mbps
                        .zip(a.link_speed_mbps)
                        .filter(|(b, n)| n < b && *n > 0)
                    {
                        (
                            Kind::LanSpeedDrop,
                            "LAN 協商掉速",
                            format!("{before} → {after} Mbps"),
                        )
                    } else {
                        continue;
                    }
                }
                _ => continue,
            };
            if kind == Kind::LanControllerDropout {
                self.down.remove(id);
            }
            let delta = new
                .filter(|a| {
                    a.mib_available
                        && old.mib_available
                        && a.interface_luid == old.interface_luid
                        && a.interface_luid != 0
                })
                .map(|a| a.mib_counters.delta(&old.mib_counters));
            if let Some(d) = delta {
                detail.push_str(&format!(
                    " · In/Out Errors +{}/+{} · Discards +{}/+{}",
                    d.in_errors, d.out_errors, d.in_discards, d.out_discards
                ));
            }
            out.push(WirelessIncident {
                kind,
                trigger: trigger.into(),
                detail: format!("{} · {detail}", old.name),
                lan_instance_id: Some(old.instance_id.clone()),
                snapshot: Some(WirelessDropoutSnapshot {
                    lan: r.lan_adapters.clone(),
                    previous_lan: Some(old.clone()),
                    lan_mib_delta: delta,
                    wifi: r.wifi_adapters.clone(),
                    bluetooth: r.bluetooth_adapters.clone(),
                    usb_anomalies: r.usb_anomalies.clone(),
                    warnings: r.warnings.clone(),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
        self.last = current;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::{BluetoothPeripheral, UsbAnomalyDevice};
    #[test]
    fn lan_edges_capture_delta_once_and_time_a_two_second_flap() {
        use diag_model::{LanAdapterInfo, LanOperStatus as Status};
        let mut r = sample();
        let mut a = LanAdapterInfo {
            instance_id: "PCI-1".into(),
            interface_luid: 3,
            is_present: true,
            mib_available: true,
            ..Default::default()
        };
        a.set_link(Status::Up, Some(2500));
        a.mib_counters.in_errors = 4;
        r.lan_adapters.push(a);
        let mut tracker = LanEdges::default();
        let t = |n| chrono::DateTime::<chrono::Utc>::UNIX_EPOCH + chrono::TimeDelta::seconds(n);
        assert!(tracker.observe(&r, t(0)).is_empty());
        r.lan_adapters[0].set_link(Status::Disconnected, None);
        r.lan_adapters[0].mib_counters.in_errors = 7;
        let flap = tracker.observe(&r, t(1));
        assert_eq!(flap[0].kind, Kind::LanLinkFlap);
        assert_eq!(
            flap[0]
                .snapshot
                .as_ref()
                .unwrap()
                .lan_mib_delta
                .unwrap()
                .in_errors,
            3
        );
        assert!(tracker.observe(&r, t(2)).is_empty());
        r.lan_adapters[0].set_link(Status::Up, Some(2500));
        let restored = tracker.observe(&r, t(3));
        assert_eq!(restored[0].kind, Kind::LanLinkRestored);
        assert_eq!(restored[0].lan_recovery_ms, Some(2000));
        assert!(restored[0].detail.contains("2.00 s") && restored[0].snapshot.is_none());
        r.lan_adapters[0].set_link(Status::Up, Some(100));
        r.lan_adapters[0].mib_counters.in_errors = 0;
        let slow = tracker.observe(&r, t(4));
        assert_eq!(slow[0].kind, Kind::LanSpeedDrop);
        assert!(slow[0].detail.contains("2500 → 100"));
        assert_eq!(
            slow[0]
                .snapshot
                .as_ref()
                .unwrap()
                .lan_mib_delta
                .unwrap()
                .in_errors,
            0
        );
        for code in [10, 43, 45] {
            let mut bad = r.clone();
            bad.lan_adapters[0].cm_prob_code = code;
            let alarm = tracker.observe(&bad, t(5));
            assert_eq!(alarm[0].kind, Kind::LanControllerDropout);
            assert!(alarm[0].snapshot.is_some());
            assert!(tracker.observe(&bad, t(6)).is_empty());
            tracker.observe(&r, t(7));
        }
        r.lan_adapters.clear();
        r.inventory_available = false;
        assert!(tracker.observe(&r, t(8)).is_empty());
        r.lan_inventory_available = true;
        assert_eq!(
            tracker.observe(&r, t(9))[0].kind,
            Kind::LanControllerDropout
        );
    }
    fn sample() -> Report {
        let mut r = Report {
            inventory_available: true,
            peripherals_available: true,
            ..Default::default()
        };
        r.bluetooth_adapters.push(Adapter {
            instance_id: "BT".into(),
            is_present: true,
            ..Default::default()
        });
        r.wifi_adapters.push(Adapter {
            instance_id: "WiFi".into(),
            is_present: true,
            ..Default::default()
        });
        r.peripherals.push(BluetoothPeripheral {
            instance_id: "headset".into(),
            connected: true,
            ..Default::default()
        });
        r
    }
    #[test]
    fn controller_loss_suppresses_cascaded_peripheral_loss_and_failed_queries() {
        let r = sample();
        let mut n = r.clone();
        n.peripherals.clear();
        let changes = detect(&r, &n);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, Kind::PeripheralDisconnect);
        assert!(changes[0].snapshot.is_none());
        assert_eq!(detect(&n, &r)[0].kind, Kind::PeripheralReconnect);
        n.peripherals_available = false;
        assert!(detect(&r, &n).is_empty());
        for code in [10, 22, 43, 45] {
            n.bluetooth_adapters[0].cm_prob_code = code;
            let changes = detect(&r, &n);
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].kind, Kind::ControllerDropout);
            assert!(changes[0].snapshot.is_some());
            assert!(detect(&n, &n).is_empty());
        }
        n.wifi_adapters.clear();
        assert!(detect(&r, &n)[0].trigger.contains("同時"));
        let captured = detect(&r, &n).remove(0).snapshot.unwrap();
        assert!(!captured.wifi[0].is_present);
        assert_eq!(captured.wifi[0].instance_id, "WiFi");
        n.inventory_available = false;
        assert!(detect(&r, &n).is_empty());
    }
    #[test]
    fn matching_vendor_on_a_named_usb_peripheral_is_not_a_controller_loss() {
        let old = sample();
        let mut new = old.clone();
        new.usb_anomalies.push(UsbAnomalyDevice {
            is_present: true,
            cm_prob_code: 43,
            name: "USB Audio".into(),
            vid: Some("0BDA".into()),
            suspected_bt_channel: true,
            ..Default::default()
        });
        assert!(detect(&old, &new).is_empty());
        new.usb_anomalies[0].name = "Unknown USB Device".into();
        assert_eq!(detect(&old, &new)[0].kind, Kind::ControllerDropout);
    }

    #[test]
    fn newly_present_usb_error_is_an_edge_not_a_level() {
        let r = sample();
        let mut n = r.clone();
        n.usb_anomalies.push(UsbAnomalyDevice {
            cm_prob_code: 43,
            descriptor_failure: true,
            ..Default::default()
        });
        assert!(detect(&r, &n).is_empty());
        n.usb_anomalies[0].is_present = true;
        let changes = detect(&r, &n);
        assert!(changes[0].snapshot.as_ref().unwrap().new_usb_43);
        assert!(detect(&n, &n).is_empty());
    }
}
