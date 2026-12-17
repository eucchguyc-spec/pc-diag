use super::{Changes, HardwareChange, key, pair};
use crate::{KernelSensorSnapshot, TempReading};

pub(crate) fn sensor_tree(
    old: &crate::UnifiedSensorTreeReport,
    new: &crate::UnifiedSensorTreeReport,
) -> Vec<HardwareChange> {
    let mut d = Changes::default();
    d.compare(
        "Sensors",
        "pawnio_status",
        &old.pawnio_status,
        &new.pawnio_status,
    );
    for (i, j) in pair(&old.nodes, &new.nodes, &[|v| key(&v.id)]) {
        let (Some(i), Some(j)) = (i, j) else {
            continue;
        };
        let (a, b) = (&old.nodes[i], &new.nodes[j]);
        if a.kind != b.kind || a.name != b.name {
            continue;
        }
        let left: Vec<_> = a.groups.iter().flat_map(|g| &g.rows).collect();
        let right: Vec<_> = b.groups.iter().flat_map(|g| &g.rows).collect();
        for (i, j) in pair(&left, &right, &[|r| key(&r.id)]) {
            let (Some(i), Some(j)) = (i, j) else {
                continue;
            };
            let (l, r) = (left[i], right[j]);
            if l.source_tier != r.source_tier
                || l.unit != r.unit
                || l.label != r.label
                || (r.source_tier == crate::SensorSourceTier::PawnIo
                    && !(old.pawnio_status.is_active() && new.pawnio_status.is_active()))
            {
                continue;
            }
            for (what, before, now) in [
                ("value", l.value, r.value),
                ("min", l.min, r.min),
                ("max", l.max, r.max),
            ] {
                if let (Some(x), Some(y)) = (before, now)
                    && x.is_finite()
                    && y.is_finite()
                {
                    d.compare(&b.name, &format!("{}.{} ({})", r.id, what, r.unit), x, y);
                }
            }
        }
    }
    d.0
}

/// Only compare measured values present on both sides. A skipped bus cycle,
/// an unknown label or an ambiguous duplicate does not mean a fan stopped.
pub(crate) fn kernel_sensors(
    old: &KernelSensorSnapshot,
    new: &KernelSensorSnapshot,
) -> Vec<HardwareChange> {
    let mut d = Changes::default();
    if key(&old.cpu_vendor) == key(&new.cpu_vendor) {
        for (field, a, b) in [
            (
                "cpu_package_temp_c",
                old.cpu_package_temp_c,
                new.cpu_package_temp_c,
            ),
            (
                "cpu_max_core_temp_c",
                old.cpu_max_core_temp_c,
                new.cpu_max_core_temp_c,
            ),
            (
                "cpu_package_power_w",
                old.cpu_package_power_w,
                new.cpu_package_power_w,
            ),
            ("cpu_vcore_v", old.cpu_vcore_v, new.cpu_vcore_v),
        ] {
            if let (Some(a), Some(b)) = (a, b) {
                d.compare("CPU", field, a, b);
            }
        }
        temperatures(
            &mut d,
            "cpu_core_temp_c",
            &old.cpu_core_temps,
            &new.cpu_core_temps,
        );
    }
    if old.superio_chip == new.superio_chip {
        temperatures(&mut d, "board_temp_c", &old.board_temps, &new.board_temps);
        for (a, b) in pair(&old.fans, &new.fans, &[|v| key(&v.label)]) {
            if let (Some(a), Some(b)) = (a, b) {
                let fan = &new.fans[b];
                d.compare(&fan.label, "fan_rpm", old.fans[a].rpm, fan.rpm);
            }
        }
    } else {
        d.compare(
            "Super I/O",
            "superio_chip",
            &old.superio_chip,
            &new.superio_chip,
        );
    }
    temperatures(&mut d, "dimm_temp_c", &old.dimm_temps, &new.dimm_temps);
    d.0
}

fn temperatures(d: &mut Changes, field: &str, old: &[TempReading], new: &[TempReading]) {
    for (a, b) in pair(old, new, &[|v| key(&v.label)]) {
        if let (Some(a), Some(b)) = (a, b) {
            d.compare(&new[b].label, field, old[a].celsius, new[b].celsius);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FanReading, PawnioStatus, SnapshotDiff, SystemSnapshot};

    fn snapshot() -> SystemSnapshot {
        let mut s = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 7, None);
        s.kernel_sensors = Some(KernelSensorSnapshot {
            status: PawnioStatus::ActiveAttached,
            cpu_vendor: "Intel".into(),
            cpu_package_temp_c: Some(44.),
            board_temps: vec![TempReading {
                label: "VRM MOS".into(),
                celsius: 62.,
            }],
            fans: vec![
                FanReading {
                    label: "CPU_FAN".into(),
                    rpm: 1100,
                },
                FanReading {
                    label: "Fan #2".into(),
                    rpm: 800,
                },
            ],
            ..Default::default()
        });
        s
    }

    #[test]
    fn active_sensor_diff_matches_labels_independently_of_order_and_platform_data() {
        let old = snapshot();
        let mut new = old.clone();
        let sensors = new.kernel_sensors.as_mut().unwrap();
        sensors.cpu_package_temp_c = Some(47.);
        sensors.board_temps[0].celsius = 68.;
        sensors.fans.reverse();
        sensors.fans[1].rpm = 1500;
        let changes = SnapshotDiff::between(&old, &new).platform_changes.unwrap();
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].field, "cpu_package_temp_c");
        assert_eq!(changes[0].old.as_f64(), Some(44.));
        assert_eq!(changes[1].target, "VRM MOS");
        assert_eq!(changes[1].new.as_f64(), Some(68.));
        assert_eq!(changes[2].target, "CPU_FAN");
        assert_eq!(changes[2].old, 1100);
        assert_eq!(changes[2].new, 1500);
    }

    #[test]
    fn omitted_inactive_unavailable_and_ambiguous_sensors_do_not_invent_deltas() {
        let old = snapshot();
        let mut json = serde_json::to_value(&old).unwrap();
        json.as_object_mut().unwrap().remove("kernel_sensors");
        let legacy: SystemSnapshot = serde_json::from_value(json).unwrap();
        assert!(legacy.kernel_sensors.is_none());
        assert!(
            SnapshotDiff::between(&legacy, &old)
                .platform_changes
                .is_none()
        );
        let mut new = old.clone();
        let sensors = new.kernel_sensors.as_mut().unwrap();
        sensors.board_temps.clear();
        sensors.cpu_package_temp_c = None;
        sensors.fans[0].rpm = 2300;
        sensors.fans.push(sensors.fans[0].clone());
        assert!(
            SnapshotDiff::between(&old, &new)
                .platform_changes
                .unwrap()
                .is_empty()
        );
        new.kernel_sensors.as_mut().unwrap().status = PawnioStatus::Disabled;
        assert!(SnapshotDiff::between(&old, &new).platform_changes.is_none());
    }
}
