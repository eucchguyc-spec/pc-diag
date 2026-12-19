use super::{Changes, HardwareChange};
use crate::{TimelineEntry, TimelineKind, UnifiedTimelineReport, ValorantReadinessReport};
use chrono::{DateTime, Utc};
use std::collections::HashSet;

pub(crate) fn readiness(
    old: &ValorantReadinessReport,
    new: &ValorantReadinessReport,
) -> Vec<HardwareChange> {
    let mut changes = Changes::default();
    changes.compare("Valorant", "overall", old.overall, new.overall);
    changes.compare(
        "Valorant",
        "blocker_count",
        old.blocker_count,
        new.blocker_count,
    );
    changes.compare(
        "Valorant",
        "warning_count",
        old.warning_count,
        new.warning_count,
    );
    // Only compare measurements available in both schema revisions.
    // A registry key timestamp alone is not an HVCI setting change.
    if let (Some(a), Some(b)) = (&old.hvci, &new.hvci) {
        changes.compare("HVCI", "state", a.state, b.state);
        for (name, old, new) in [
            (
                "scenario_enabled",
                a.sources.scenario_enabled,
                b.sources.scenario_enabled,
            ),
            (
                "wmi_configured",
                a.sources.wmi_configured,
                b.sources.wmi_configured,
            ),
            ("wmi_running", a.sources.wmi_running, b.sources.wmi_running),
        ] {
            if let (Some(old), Some(new)) = (old, new) {
                changes.compare("HVCI", name, old, new);
            }
        }
    }
    // A timestamp or a process appearing in only one sampling instant is
    // not a hardware change. Compare measured service states only.
    if let (Some(a), Some(b)) = (&old.runtime, &new.runtime) {
        for (name, x, y) in [
            ("PawnIO", &a.pawnio_service, &b.pawnio_service),
            (
                "pc_diag_pawnio",
                &a.managed_pawnio_service,
                &b.managed_pawnio_service,
            ),
        ] {
            if !x.is_empty() && !y.is_empty() {
                changes.compare(name, "service_state", x, y);
            }
        }
    }
    // Ignore presentation order, translated labels and handbook edits.
    for after in &new.checks {
        let Some(before) = old
            .checks
            .iter()
            .find(|c| !c.id.is_empty() && c.id == after.id)
        else {
            continue;
        };
        let target = if after.label.is_empty() {
            &after.id
        } else {
            &after.label
        };
        changes.compare(target, "status", before.status, after.status);
        // Older snapshots used a different handbook and appended a platform
        // fallback to the observed value. Compare the shared measurements.
        if after.id == "hvci" && old.hvci.is_some() != new.hvci.is_some() {
            let (old_state, old_vbs) = legacy_hvci_parts(&before.observed_value);
            let (new_state, new_vbs) = legacy_hvci_parts(&after.observed_value);
            changes.compare(target, "observed_value", old_state, new_state);
            if let (Some(a), Some(b)) = (old_vbs, new_vbs) {
                changes.compare(target, "vbs_status", a, b);
            }
            continue;
        }
        changes.compare(
            target,
            "observed_value",
            &before.observed_value,
            &after.observed_value,
        );
        changes.compare(
            target,
            "related_code",
            &before.related_code,
            &after.related_code,
        );
    }
    changes.0
}

fn legacy_hvci_parts(value: &str) -> (&str, Option<&str>) {
    let mut fields = value.split(" · ");
    let state = match fields.next().unwrap_or_default() {
        "Off (setting)" | "Configured, off" => "Off",
        other => other,
    };
    (state, fields.find_map(|s| s.strip_prefix("VBS ")))
}

fn number(text: &str) -> Option<u32> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        text.parse().ok()
    }
}

fn installed_package(e: &TimelineEntry) -> bool {
    // Successful transitions also include Staged and Absent. Native state
    // takes precedence over its localized display string.
    const INSTALLED: u32 = 5112;
    [
        "IntendedPackageState",
        "targetPackageState",
        "PackageState",
        "IntendedPackageStateTextized",
    ]
    .iter()
    .find_map(|&key| e.details.get(key).filter(|s| !s.trim().is_empty()))
    .is_some_and(|state| {
        number(state) == Some(INSTALLED) || state.trim().eq_ignore_ascii_case("Installed")
    })
}

fn installation(e: &TimelineEntry) -> bool {
    if e.kind != TimelineKind::Activity {
        return false;
    }
    match e.source.as_str() {
        "WindowsUpdateClient 19" | "SCM 7045" => true,
        "UserPnp 20001" | "Kernel-PnP 400" => {
            e.details
                .get("InstallStatus")
                .is_none_or(|value| number(value) == Some(0))
                && e.details.get("DeviceUpdated").is_none_or(|updated| {
                    updated.trim().eq_ignore_ascii_case("true") || number(updated) == Some(1)
                })
        }
        "Servicing 2" => {
            installed_package(e)
                && e.details
                    .get("ErrorCode")
                    .or_else(|| e.details.get("errorCode"))
                    .is_none_or(|value| number(value) == Some(0))
        }
        // 410 reports a device start. No new driver is implied.
        _ => false,
    }
}

pub(crate) fn installations(
    old: &UnifiedTimelineReport,
    new: &UnifiedTimelineReport,
    captured: DateTime<Utc>,
) -> Vec<HardwareChange> {
    let mut seen: HashSet<_> = old
        .entries
        .iter()
        .filter(|e| installation(e))
        .map(|e| e.id.as_str())
        .collect();
    let mut changes = Changes::default();
    // A wider lookback or restored channel access can reveal old records.
    // Only report successful operations after the previous capture boundary.
    for entry in &new.entries {
        if entry.timestamp_utc > captured
            && installation(entry)
            && !entry.id.is_empty()
            && seen.insert(entry.id.as_str())
        {
            changes.compare(
                &entry.source,
                &entry.timestamp_utc.to_rfc3339(),
                None,
                Some(&entry.summary),
            );
        }
    }
    changes.0
}
