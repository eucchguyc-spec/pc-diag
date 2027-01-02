//! The destructive script is embedded and private. The only entry point
//! accepts the proof obtained from a successful, current preflight.
use super::{
    preflight::{Checked, root},
    safety,
};
use diag_model::{RmaCloneRequest as Request, RmaDiskInfo as Disk, RmaTargetMode};
use diag_platform::rma_clone::{inventory as inv, tools};
use std::{io, path::Path, sync::atomic::AtomicBool};
use windows::{
    Win32::Storage::FileSystem::{DeleteVolumeMountPointW, GetVolumeNameForVolumeMountPointW},
    core::HSTRING,
};

const PROGRAM: &str = include_str!("../../../diag-platform/src/rma_clone/partition.ps1");

fn failure(msg: &'static str) -> io::Error {
    io::Error::other(msg)
}

pub(super) fn volume_id(c: char) -> io::Result<Vec<u16>> {
    let path = HSTRING::from(root(c).as_os_str());
    let mut id = vec![0u16; 128];
    // SAFETY: drive root is terminated, caller owns the complete output buffer.
    unsafe { GetVolumeNameForVolumeMountPointW(&path, &mut id) }.map_err(io::Error::other)?;
    if id[0] == 0 {
        return Err(failure("RMA:UnknownVolume"));
    }
    Ok(id)
}

// Trust the volume identity reported by the partition object, never just
// whichever volume happens to have the expected letter after the tool exits.
fn guid_path(raw: &str) -> io::Result<String> {
    const PREFIX: &str = r"\\?\Volume{";
    let invalid = || failure("RMA:InvalidVolumePath");
    let id = raw
        .get(PREFIX.len()..)
        .and_then(|s| s.strip_suffix(r"}\"))
        .ok_or_else(invalid)?;
    if !raw
        .get(..PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(PREFIX))
        || id.len() != 36
        || !id.is_ascii()
        || windows::core::GUID::try_from(id)
            .map_err(|_| invalid())?
            .to_u128()
            == 0
    {
        return Err(invalid());
    }
    Ok(format!("{PREFIX}{}}}\\", id.to_ascii_lowercase()))
}

fn matches_volume(letter: char, expected: &str) -> io::Result<bool> {
    let id = volume_id(letter)?;
    let end = id
        .iter()
        .position(|&n| n == 0)
        .ok_or_else(|| failure("RMA:MalformedVolumeID"))?;
    let path = String::from_utf16(&id[..end]).map_err(io::Error::other)?;
    Ok(guid_path(&path)? == expected)
}

fn verify_disk(d: &Disk) -> io::Result<()> {
    let current = inv::disks()?;
    if !current.iter().any(|x| {
        safety::same_disk(x, d)
            && !x.protection_unknown
            && !x.is_system_disk
            && !x.is_boot_disk
            && !x.is_program_disk
            && !x.has_pagefile
            && !x.has_crashdump
            && !x.is_offline
            && !x.is_read_only
    }) {
        return Err(failure("RMA:目標磁碟在操作期間已變更或受保護"));
    }
    Ok(())
}

pub(super) struct Layout<'a> {
    disk: &'a Disk,
    pub efi: char,
    pub win: char,
    efi_id: String,
    win_id: String,
    mounted: bool,
}
impl<'a> Layout<'a> {
    pub fn create(
        checked: &Checked,
        req: &'a Request,
        wim: &Path,
        size: u64,
        cancel: &AtomicBool,
        mut progress: impl FnMut(&str),
    ) -> io::Result<Self> {
        if req.dry_run || !crate::security::is_elevated() {
            return Err(failure("RMA:ExecutionDenied"));
        }
        let disk = req.target.as_ref().ok_or_else(|| failure("RMA:NoTarget"))?;
        let [efi, win] =
            safety::letters(&checked.facts.letters).ok_or_else(|| failure("RMA:Letters"))?;
        checked.revalidate(req, size, wim, [efi, win])?;
        tools::check_cancel(cancel)?;
        let mut cmd = tools::storage_program()?;
        cmd.arg(PROGRAM)
            .env("RMA_ACTION", "rebuild")
            .env("RMA_NUMBER", disk.disk_number.to_string())
            .env("RMA_CONFIRM", req.confirmation.trim())
            .env("RMA_UID", disk.unique_id.trim())
            .env("RMA_MODEL", disk.model.trim())
            .env("RMA_SERIAL", disk.serial.trim())
            .env("RMA_BUS", &disk.bus_type)
            .env("RMA_SIZE", disk.size_bytes.to_string())
            .env(
                "RMA_INTERNAL",
                if req.target_mode == RmaTargetMode::InternalMigration
                    && req.options.allow_internal_target
                {
                    "1"
                } else {
                    "0"
                },
            )
            .env("RMA_EFI", efi.to_string())
            .env("RMA_WIN", win.to_string())
            .env("RMA_LABEL", &req.options.volume_label);
        let mut layout = Self {
            disk,
            efi,
            win,
            efi_id: String::new(),
            win_id: String::new(),
            mounted: false,
        };
        let mut ready = false;
        let mut esp_ready = false;
        let mut invalid = false;
        let run = tools::run_storage(
            cmd,
            cancel,
            || checked.revalidate(req, size, wim, [efi, win]),
            |line| {
                if let Some(value) = line.strip_prefix("RMA:EFIVolume=") {
                    if let Ok(guid) = guid_path(value)
                        && layout.efi_id.is_empty()
                    {
                        layout.efi_id = guid;
                        layout.mounted = true;
                    } else {
                        invalid = true
                    }
                } else if line == "RMA:EFIReady" {
                    invalid |= layout.efi_id.is_empty() || esp_ready;
                    esp_ready = true;
                } else if let Some(value) = line.strip_prefix("RMA:WinVolume=") {
                    if let Ok(guid) = guid_path(value)
                        && esp_ready
                        && layout.win_id.is_empty()
                        && guid != layout.efi_id
                    {
                        layout.win_id = guid;
                    } else {
                        invalid = true
                    }
                } else if line == "RMA:LayoutReady" {
                    invalid |= ready || layout.win_id.is_empty();
                    ready = true;
                }
                progress(line)
            },
        );
        if let Err(err) = run {
            return Err(match layout.unmount() {
                Ok(()) => err,
                Err(e) => io::Error::other(format!("{err} · EFI 清理失敗 {e}")),
            });
        }
        if !ready || !esp_ready || invalid || !layout.mounted {
            return Err(failure("RMA:IncompleteLayout"));
        }
        layout.check()?;
        Ok(layout)
    }
    pub fn windows_guid(&self) -> &str {
        &self.win_id
    }
    pub fn check(&self) -> io::Result<()> {
        verify_disk(self.disk)?;
        for (c, id) in [(self.efi, &self.efi_id), (self.win, &self.win_id)] {
            if !matches_volume(c, id)? || inv::disk_for_path(&root(c))? != self.disk.disk_number {
                return Err(failure("RMA:磁碟代號或目標分區已被替換"));
            }
        }
        Ok(())
    }
    pub fn unmount(&mut self) -> io::Result<()> {
        if !self.mounted {
            return Ok(());
        }
        if inv::free_letters()?.contains(&self.efi) {
            self.mounted = false;
            return Ok(());
        }
        if self.efi_id.is_empty()
            || !matches_volume(self.efi, &self.efi_id)?
            || inv::disk_for_path(&root(self.efi))? != self.disk.disk_number
        {
            return Err(failure("RMA:EFI 掛載身份無法確認，沒有移除其他磁碟代號"));
        }
        verify_disk(self.disk)?;
        let path = HSTRING::from(root(self.efi).as_os_str());
        // SAFETY: verified volume GUID, disk identity and assigned root. This
        // removes only the temporary access path, not the partition.
        unsafe { DeleteVolumeMountPointW(&path) }.map_err(io::Error::other)?;
        if !inv::free_letters()?.contains(&self.efi) {
            return Err(failure("RMA:EFI 代號仍在使用"));
        }
        self.mounted = false;
        Ok(())
    }
}
impl Drop for Layout<'_> {
    fn drop(&mut self) {
        let _ = self.unmount();
    }
}

#[cfg(test)]
#[test]
fn mount_identity_rejects_ambiguous_names_and_preserves_real_guid() {
    let volume = r"\\?\Volume{9bf40534-cbcc-401d-a5d8-95f21f9433e9}\";
    assert_eq!(guid_path(&volume.to_ascii_uppercase()).unwrap(), volume);
    for invalid in [
        "",
        r"C:\",
        r"\\?\Volume{00000000-0000-0000-0000-000000000000}\",
        r"\\?\Volume{bad}\",
        &format!("{volume}Windows"),
        &format!("{volume}\0"),
    ] {
        assert!(guid_path(invalid).is_err());
    }
}

#[cfg(test)]
#[test]
fn fixed_program_rechecks_identity_and_never_formats_by_drive_letter() {
    let code = PROGRAM.replace("\r\n", "\n");
    let (before, after) = code.split_once("Clear-Disk -InputObject $disk").unwrap();
    for required in [
        "$d.IsBoot",
        "$d.IsSystem",
        "$d.UniqueId",
        "$d.BusType",
        "$d.Size",
        "$env:RMA_CONFIRM",
        "$env:RMA_INTERNAL",
        "Assert-RmaLetterFree $winLetter",
    ] {
        assert!(before.contains(required), "{required}");
    }
    assert_eq!(after.matches("Format-Volume -Partition").count(), 2);
    let gate = before
        .rfind("\nConfirm-RmaStart\n")
        .expect("final parent authorization");
    assert!(gate > before.rfind("Assert-RmaPartitionMap $disk").unwrap());
    assert!(gate < before.find("RMA:LayoutStarted").unwrap());
    assert!(
        before.contains("RMA:AwaitingConsent")
            && before.contains("[Console]::ReadLine() -cne 'PROCEED'")
    );
    assert!(before.contains("[guid]$live.Guid -ne [guid]$created.Guid"));
    assert!(after.contains("RMA:EFIVolume=") && after.contains("RMA:WinVolume="));
    assert!(!PROGRAM.to_ascii_lowercase().contains(" /s"));
    assert!(!PROGRAM.contains("Invoke-Expression"));
    assert!(!PROGRAM.contains("Format-Volume -DriveLetter"));
    assert!(after.contains("-Size 260MB") && after.contains("-UseMaximumSize"));
}
