//! Instance IDs are case-insensitive. A missing provider field, an ambiguous
//! duplicate or a partially collected inventory is not evidence of removal.
use super::{Changes, HardwareChange, key};
use crate::{DeviceEntry, DeviceHealthStatus, DevicesDriversReport};
use std::collections::BTreeMap;

fn unique(report: &DevicesDriversReport) -> BTreeMap<String, Option<&DeviceEntry>> {
    let mut items = BTreeMap::new();
    for d in &report.devices {
        let id = key(&d.instance_id);
        if !id.is_empty() {
            items
                .entry(id)
                .and_modify(|item| *item = None)
                .or_insert(Some(d));
        }
    }
    items
}

pub(crate) fn devices(a: &DevicesDriversReport, b: &DevicesDriversReport) -> Vec<HardwareChange> {
    let mut d = Changes::default();
    let old = unique(a);
    let new = unique(b);
    for (id, entry) in &new {
        let Some(after) = entry else {
            continue;
        };
        let target = &after.instance_id;
        let before = match old.get(id) {
            Some(Some(value)) => *value,
            Some(None) => continue,
            None => {
                if a.inventory_complete {
                    d.compare(target, "device.present", false, true);
                    if after.is_problem() {
                        d.compare(
                            target,
                            "device.problem_code",
                            None::<u32>,
                            after.problem_code(),
                        );
                    }
                }
                continue;
            }
        };
        if !matches!(before.status, DeviceHealthStatus::Unknown)
            && !matches!(after.status, DeviceHealthStatus::Unknown)
        {
            if before.problem_code() != after.problem_code() {
                d.compare(
                    target,
                    "device.problem_code",
                    before.problem_code(),
                    after.problem_code(),
                );
            } else {
                d.compare(
                    target,
                    "device.status",
                    before.status_label(),
                    after.status_label(),
                );
            }
        }
        for (field, previous, current) in [
            (
                "driver_version",
                &before.driver_version,
                &after.driver_version,
            ),
            ("driver_date", &before.driver_date, &after.driver_date),
            ("driver_inf", &before.driver_inf, &after.driver_inf),
            (
                "driver_service",
                &before.driver_service,
                &after.driver_service,
            ),
            (
                "driver_provider",
                &before.driver_provider,
                &after.driver_provider,
            ),
            (
                "driver_binary_path",
                &before.driver_binary_path,
                &after.driver_binary_path,
            ),
        ] {
            if let (Some(x), Some(y)) = (previous, current)
                && !x.is_empty()
                && !y.is_empty()
            {
                d.compare(target, field, x, y);
            }
        }
        if let (Some(x), Some(y)) = (before.is_signed, after.is_signed) {
            d.compare(target, "driver_signed", x, y);
        }
        if let (Some(x), Some(y)) = (&before.usb_detail, &after.usb_detail) {
            if let (Some(x), Some(y)) = (&x.reported_speed, &y.reported_speed) {
                d.compare(target, "usb.reported_speed", x, y);
            }
            d.compare(
                target,
                "usb.descriptor_failed",
                x.is_descriptor_failed,
                y.is_descriptor_failed,
            );
            d.compare(
                target,
                "usb.disconnect_storm",
                x.has_disconnect_storm,
                y.has_disconnect_storm,
            );
            d.compare(
                target,
                "usb.recent_disconnect_count",
                x.recent_disconnect_count,
                y.recent_disconnect_count,
            );
        }
    }
    if b.inventory_complete {
        for (id, entry) in old {
            if let Some(device) = entry
                && !new.contains_key(&id)
            {
                d.compare(&device.instance_id, "device.present", true, false);
            }
        }
    }
    d.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SnapshotDiff, SystemSnapshot};

    #[test]
    fn compares_exact_instances_and_new_problems_without_promoting_partial_data() {
        let mut a = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 7, None);
        let b = DevicesDriversReport {
            devices: vec![DeviceEntry {
                instance_id: r"USB\VID_1234&PID_ABCD\X".into(),
                status: DeviceHealthStatus::Healthy,
                driver_version: Some("1.1".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        a.devices_drivers = Some(b.clone());
        let mut changed = b.clone();
        let entry = &mut changed.devices[0];
        entry.instance_id.make_ascii_lowercase();
        entry.status = DeviceHealthStatus::Problem {
            problem_code: 43,
            code_name: "CM_PROB_FAILED_POST_START".into(),
        };
        entry.driver_version = Some("1.2".into());
        let mut new = a.clone();
        new.devices_drivers = Some(changed.clone());
        let rows = SnapshotDiff::between(&a, &new).devices_changes.unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .any(|row| row.field == "device.problem_code" && row.new == 43)
        );
        assert!(
            rows.iter()
                .any(|row| row.field == "driver_version" && row.old == "1.1" && row.new == "1.2")
        );
        let mut legacy = serde_json::to_value(&a).unwrap();
        legacy.as_object_mut().unwrap().remove("devices_drivers");
        let legacy: SystemSnapshot = serde_json::from_value(legacy).unwrap();
        assert!(
            SnapshotDiff::between(&legacy, &new)
                .devices_changes
                .is_none()
        );
        changed.devices.push(changed.devices[0].clone());
        assert!(devices(&b, &changed).is_empty());
        changed.devices.clear();
        changed.inventory_complete = false;
        assert!(devices(&b, &changed).is_empty());
        changed.inventory_complete = true;
        assert_eq!(devices(&b, &changed)[0].field, "device.present");
    }
}
