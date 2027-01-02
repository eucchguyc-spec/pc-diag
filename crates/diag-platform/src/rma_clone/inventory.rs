//! Read-only RMA inventory. Device numbers are a routing aid, never consent.
//! Re-open and validate the chosen hardware immediately before any operation.
mod native;
mod protection;
mod provider;
mod volumes;

use diag_model::RmaDiskInfo as Disk;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
};

pub use volumes::{disk_for_path, free_letters, windows_drive};

type Disks = BTreeMap<u32, Disk>;

fn block(disk: &mut Disk, reason: impl Into<String>) {
    disk.protection_unknown = true;
    disk.protection_notes.push(reason.into());
}
fn block_all(disks: &mut Disks, reason: &str) {
    for disk in disks.values_mut() {
        block(disk, reason);
    }
}

fn invalid(code: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, code)
}

fn bus_name(bus: u32) -> &'static str {
    match bus {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        4 => "1394",
        5 => "SSA",
        6 => "Fibre",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        14 => "Virtual",
        15 => "FileBackedVirtual",
        16 => "StorageSpaces",
        17 => "NVMe",
        18 => "SCM",
        19 => "UFS",
        _ => "Unknown",
    }
}

fn reject_ambiguous(disks: &mut Disks) {
    let mut seen = BTreeSet::new();
    let mut repeated = BTreeSet::new();
    for disk in disks.values() {
        let id = disk.unique_id.trim().to_uppercase();
        if !seen.insert(id.clone()) {
            repeated.insert(id);
        }
    }
    for disk in disks.values_mut() {
        let id = disk.unique_id.trim().to_uppercase();
        if id.is_empty() {
            block(disk, "Missing UniqueId");
        } else if repeated.contains(&id) {
            block(disk, "Duplicate UniqueId");
        }
        if disk.bus_type == "Unknown" || disk.size_bytes == 0 || disk.model.trim().is_empty() {
            block(disk, "Incomplete disk metadata");
        }
    }
}

// A file-backed Windows volume or Storage Spaces device may depend on a
// different PhysicalDrive. Without a complete backing map, excluding only
// the virtual disk number would leave its host disk available for erasure.
fn protect_unresolved_backing(disks: &mut Disks) {
    if disks.values().any(|d| {
        (d.is_boot_disk
            || d.is_system_disk
            || d.has_pagefile
            || d.has_crashdump
            || d.is_program_disk
            || d.volumes
                .iter()
                .any(|v| v.drive_letter.is_some_and(|c| c.eq_ignore_ascii_case(&'C'))))
            && matches!(
                d.bus_type.as_str(),
                "" | "Unknown" | "Virtual" | "FileBackedVirtual" | "StorageSpaces" | "iSCSI"
            )
    }) {
        block_all(disks, "Protected volume has unresolved physical backing");
    }
}

pub fn disks() -> io::Result<Vec<Disk>> {
    let mut disks = provider::disks().unwrap_or_default();
    // Provider availability alone cannot prove that a numbered physical device
    // is still the same bus and capacity. Also list native fallback rows when
    // the user lacks Storage-provider access, always marked ineligible.
    native::reconcile(&mut disks)?;
    reject_ambiguous(&mut disks);
    if !disks.values().any(|d| d.is_boot_disk) || !disks.values().any(|d| d.is_system_disk) {
        block_all(&mut disks, "No verified system or boot partition");
    }
    if let Err(e) = volumes::attach(&mut disks) {
        block_all(&mut disks, &format!("Volume inventory · {e}"));
    }
    if let Err(e) = protection::apply(&mut disks) {
        block_all(&mut disks, &format!("Protected locations · {e}"));
    }
    match std::env::current_exe().and_then(|exe| disk_for_path(&exe)) {
        Ok(number) if disks.contains_key(&number) => {
            if let Some(disk) = disks.get_mut(&number) {
                disk.is_program_disk = true;
            }
        }
        _ => block_all(&mut disks, "Cannot identify pc-diag's physical disk"),
    }
    protect_unresolved_backing(&mut disks);
    Ok(disks.into_values().collect())
}

fn mark(disks: &mut Disks, path: &Path, set: impl FnOnce(&mut Disk)) -> io::Result<()> {
    let number = disk_for_path(path)?;
    let disk = disks
        .get_mut(&number)
        .ok_or_else(|| invalid("RMA:UnmappedProtectedVolume"))?;
    set(disk);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bus_type_is_not_inferred_from_the_model_or_removability() {
        for (code, label) in [
            (7, "USB"),
            (17, "NVMe"),
            (11, "SATA"),
            (8, "RAID"),
            (14, "Virtual"),
            (15, "FileBackedVirtual"),
            (16, "StorageSpaces"),
            (0, "Unknown"),
            (99, "Unknown"),
        ] {
            assert_eq!(bus_name(code), label);
        }
    }
    #[test]
    fn missing_or_repeated_hardware_identity_never_authorizes_a_number() {
        let mut disks: Disks = ["A", " a ", "", "B"]
            .into_iter()
            .enumerate()
            .map(|(i, id)| {
                (
                    i as u32,
                    Disk {
                        unique_id: id.into(),
                        model: "USB".into(),
                        bus_type: "USB".into(),
                        size_bytes: 100,
                        ..Default::default()
                    },
                )
            })
            .collect();
        reject_ambiguous(&mut disks);
        for i in 0..3 {
            assert!(disks[&i].protection_unknown);
        }
        assert!(!disks[&3].protection_unknown);
    }

    #[test]
    fn unresolved_virtual_backing_of_any_protected_location_blocks_other_disks() {
        let roles: &[fn(&mut Disk)] = &[
            |d| d.is_boot_disk = true,
            |d| d.is_system_disk = true,
            |d| d.has_pagefile = true,
            |d| d.has_crashdump = true,
            |d| d.is_program_disk = true,
            |d| {
                d.volumes.push(diag_model::RmaVolumeInfo {
                    drive_letter: Some('C'),
                    ..Default::default()
                })
            },
        ];
        for bus in ["Virtual", "FileBackedVirtual", "StorageSpaces", "Unknown"] {
            for role in roles {
                let mut disks = Disks::new();
                disks.insert(
                    0,
                    Disk {
                        bus_type: "SATA".into(),
                        ..Default::default()
                    },
                );
                disks.insert(
                    1,
                    Disk {
                        disk_number: 1,
                        bus_type: bus.into(),
                        ..Default::default()
                    },
                );
                protect_unresolved_backing(&mut disks);
                assert!(!disks[&0].protection_unknown);
                role(disks.get_mut(&1).unwrap());
                protect_unresolved_backing(&mut disks);
                assert!(
                    disks
                        .values()
                        .all(|d| d.protection_unknown && !d.protection_notes.is_empty())
                );
            }
        }
    }
}
